use std::{
    io::{BufRead, BufReader, Read, pipe},
    process::{Child, Command, ExitStatus, Stdio},
    sync::{
        Arc, Condvar, Mutex,
        atomic::{AtomicBool, AtomicU64, Ordering},
    },
    time::{Duration, Instant},
};

use crate::{
    application::{AudioPlayback, PlayerExit, PlayerFault},
    core::playback::{EqualizerPreset, ffplay_audio_filter, mpv_audio_filter},
    domain::{PlaybackError, Station, sanitize_diagnostic_text},
};

use super::mpv_control::{Endpoint, RunningSound, Sound};
use super::process::background_command;
#[cfg(any(windows, target_os = "macos"))]
use super::process::find_player;
use super::recover_lock;

/// A player that ran this long before exiting is taken to have played.
/// mpv and ffplay say little about why they exited (ffplay exits 0 even
/// when it cannot open the URL), so a quick exit counts as a failure.
pub const PLAYED_AFTER: Duration = Duration::from_secs(5);

/// mpv's exit code when none of the files it was given could be played.
const MPV_NOTHING_PLAYED: i32 = 2;
/// Exit codes of an mpv that never got as far as the stream: its own for a
/// failed start or an unknown option, and those the system's loader and shell
/// use for a program that cannot run, such as one missing a library.
const MPV_COULD_NOT_RUN: [i32; 3] = [1, 126, 127];
/// mpv's exit code when it was quit by a signal or by its own quit command.
const MPV_QUIT: i32 = 4;
/// ffplay's exit code when SIGTERM or SIGINT stopped it.
const FFPLAY_SIGNALLED: i32 = 123;

/// Read a player's exit: `status` after `ran` time.
pub fn classify_exit(status: ExitStatus, ran: Duration) -> PlayerExit {
    match status.code() {
        None | Some(MPV_QUIT | FFPLAY_SIGNALLED) => PlayerExit::Interrupted,
        Some(MPV_NOTHING_PLAYED) => PlayerExit::Failed,
        Some(_) if ran < PLAYED_AFTER => PlayerExit::Failed,
        Some(_) => PlayerExit::Played,
    }
}

/// What a player's output told about the stream, for [`classify`].
#[derive(Debug, Clone, Copy, Default)]
struct Observed {
    /// `None` when the player cannot tell.
    started: Option<bool>,
    /// The playback position moved, so sound was coming out.
    advanced: bool,
    no_sound_device: bool,
}

/// [`classify_exit`], knowing what was `seen` of playback: a player that ran
/// long but never started, such as one stopped at the start ceiling or a
/// stall that ended on its own, did not play. One that crashed, could not
/// start or had no sound device is the problem itself, not the station.
fn classify(status: ExitStatus, ran: Duration, seen: Observed) -> PlayerExit {
    let played = seen.advanced || (seen.started.is_none() && ran >= PLAYED_AFTER);
    if crashed(status) {
        return if played {
            PlayerExit::Played
        } else {
            PlayerExit::Unusable(PlayerFault::CouldNotRun)
        };
    }
    if seen.started == Some(false)
        && (killed_at_launch(status, ran)
            || matches!(status.code(), Some(code) if MPV_COULD_NOT_RUN.contains(&code)))
    {
        return PlayerExit::Unusable(PlayerFault::CouldNotRun);
    }
    match classify_exit(status, ran) {
        // Lost while playing, as when headphones are unplugged: the next
        // attempt may find another device.
        PlayerExit::Failed if seen.no_sound_device && played => PlayerExit::Played,
        PlayerExit::Failed if seen.no_sound_device => {
            PlayerExit::Unusable(PlayerFault::NoSoundDevice)
        }
        PlayerExit::Played if seen.started == Some(false) => PlayerExit::Failed,
        exit => exit,
    }
}

/// Whether the system ended the process for a fault of its own, rather than
/// a signal someone sent to stop it.
fn crashed(status: ExitStatus) -> bool {
    #[cfg(unix)]
    {
        use signal_hook::consts::{SIGABRT, SIGBUS, SIGFPE, SIGILL, SIGSEGV, SIGSYS, SIGTRAP};
        use std::os::unix::process::ExitStatusExt as _;
        matches!(
            status.signal(),
            Some(SIGABRT | SIGBUS | SIGFPE | SIGILL | SIGSEGV | SIGSYS | SIGTRAP)
        )
    }
    // Windows reports a crash or a missing DLL as an NTSTATUS error, which is
    // negative here. Ctrl-C has one too.
    #[cfg(windows)]
    {
        const STATUS_CONTROL_C_EXIT: i32 = 0xC000_013A_u32.cast_signed();
        status
            .code()
            .is_some_and(|code| code < 0 && code != STATUS_CONTROL_C_EXIT)
    }
}

/// macOS kills a program whose signature it does not accept as it starts.
fn killed_at_launch(status: ExitStatus, ran: Duration) -> bool {
    #[cfg(unix)]
    {
        use std::os::unix::process::ExitStatusExt as _;
        status.signal() == Some(signal_hook::consts::SIGKILL) && ran < Duration::from_secs(1)
    }
    #[cfg(windows)]
    {
        let _ = (status, ran);
        false
    }
}

#[derive(Default)]
struct PlayerInner {
    generation: u64,
    active_child: Option<Child>,
    observation: Option<SharedObservation>,
    started: Option<Instant>,
    last_exit: Option<PlayerExit>,
    fault_details: Option<String>,
    running_sound: Option<RunningSound>,
}

pub struct HttpAudioPlayer {
    inner: Mutex<PlayerInner>,
    /// The configured sound, which the running player may not have yet.
    sound: Mutex<Sound>,
    live_sound: AtomicBool,
}

impl HttpAudioPlayer {
    pub fn new() -> Self {
        Self::default()
    }

    /// What is known of an exited player's playback, and its last message.
    fn final_observation(observation: Option<&SharedObservation>) -> (Observed, Option<String>) {
        let Some(observation) = observation else {
            return (Observed::default(), None);
        };
        let deadline = Instant::now() + OUTPUT_GRACE;
        let mut seen = recover_lock(&observation.state);
        while !seen.ended {
            let remaining = deadline.saturating_duration_since(Instant::now());
            if remaining.is_zero() {
                break;
            }
            let (guard, timeout) = observation
                .ended_signal
                .wait_timeout(seen, remaining)
                .unwrap_or_else(std::sync::PoisonError::into_inner);
            seen = guard;
            if timeout.timed_out() {
                break;
            }
        }
        (
            Observed {
                started: seen.reports_start.then_some(seen.started),
                advanced: seen.advanced,
                no_sound_device: seen.no_sound_device,
            },
            seen.last_message.take(),
        )
    }

    fn change_sound(&self, change: impl FnOnce(&mut Sound)) {
        let sound = {
            let mut sound = recover_lock(&self.sound);
            change(&mut sound);
            *sound
        };
        if let Some(running) = &recover_lock(&self.inner).running_sound {
            running.change_to(sound);
        }
    }
}

impl Default for HttpAudioPlayer {
    fn default() -> Self {
        Self {
            inner: Mutex::new(PlayerInner::default()),
            sound: Mutex::new(Sound {
                equalizer: EqualizerPreset::default(),
                volume_percent: 70,
            }),
            live_sound: AtomicBool::new(false),
        }
    }
}

/// Reap `child` if it has already exited. Otherwise kill it and wait so the
/// process is neither orphaned nor left as a zombie.
fn finish_child(mut child: Child) {
    if matches!(child.try_wait(), Ok(Some(_))) {
        return;
    }
    let _ = child.kill();
    let _ = child.wait();
}

/// What mpv prints once playback has started. `--term-playing-msg` expands
/// `${…}` and backslash escapes, so it has neither.
const STARTED_MARKER: &str = "radio-slate:playback-started";

const POSITION_PREFIX: &str = "radio-slate:position=";

const TITLE_PREFIX: &str = "radio-slate:title=";

/// mpv's `filename`, printed before the title: without a title tag,
/// `media-title` falls back to it, and that is not a song.
const FILENAME_PREFIX: &str = "radio-slate:filename=";

/// How mpv says that it has no sound output, from 0.32 through 0.42. Its exit
/// code is the one for a stream it cannot play, so only this tells the two
/// apart. If the wording changes, the station is blamed again; nothing breaks.
const NO_SOUND_DEVICE: &[u8] = b"Could not open/initialize audio device";

/// Longest part of a player's own message kept for an error.
const MAX_FAULT_DETAILS: usize = 300;

/// How long to wait for the end of an exited player's output. It is normally
/// there already.
const OUTPUT_GRACE: Duration = Duration::from_millis(100);

/// Monotonic revision generator so every title change gets a unique non-zero ID.
static NEXT_TITLE_REVISION: AtomicU64 = AtomicU64::new(1);

fn next_title_revision() -> u64 {
    NEXT_TITLE_REVISION.fetch_add(1, Ordering::Relaxed)
}

#[derive(Default)]
struct PlaybackObservation {
    reports_start: bool,
    started: bool,
    last_position: Option<u64>,
    last_progress: Option<Instant>,
    /// The position moved, rather than only being reported once.
    advanced: bool,
    no_sound_device: bool,
    /// The last line that was not an observation, which says why when the
    /// player could not run.
    last_message: Option<String>,
    /// The output has been read to its end.
    ended: bool,
    stream_url: String,
    /// What mpv shows as the title when the stream has none.
    file_name: Option<String>,
    current_title: Option<String>,
    title_revision: u64,
}

impl PlaybackObservation {
    fn for_mpv(url: &str) -> Self {
        Self {
            reports_start: true,
            stream_url: url.to_owned(),
            title_revision: next_title_revision(),
            ..Self::default()
        }
    }

    fn for_ffplay(url: &str) -> Self {
        Self {
            reports_start: false,
            stream_url: url.to_owned(),
            title_revision: next_title_revision(),
            ..Self::default()
        }
    }

    fn set_title(&mut self, raw_title: &str) {
        let raw_title = raw_title.trim();
        if raw_title.is_empty()
            || raw_title == self.stream_url
            || self.file_name.as_deref() == Some(raw_title)
        {
            if self.current_title.take().is_some() {
                self.title_revision = next_title_revision();
            }
        } else if self.current_title.as_deref() != Some(raw_title) {
            self.current_title = Some(raw_title.to_owned());
            self.title_revision = next_title_revision();
        }
    }

    #[cfg(test)]
    fn observe(&mut self, line: &[u8], now: Instant) {
        self.observe_with_clock(line, || now);
    }

    fn observe_line(&mut self, line: &[u8]) {
        self.observe_with_clock(line, Instant::now);
    }

    fn observe_with_clock(&mut self, line: &[u8], now: impl FnOnce() -> Instant) {
        let mut line = line.trim_ascii_end();
        // Older mpv versions clear or move the terminal cursor even when
        // their status output is piped.
        while let Some(rest) = line
            .strip_prefix(b"\r")
            .or_else(|| line.strip_prefix(b"\x1b[K"))
            .or_else(|| line.strip_prefix(b"\x1b[A"))
        {
            line = rest;
        }
        if line == STARTED_MARKER.as_bytes() {
            self.started = true;
        } else if let Some(position) = line
            .strip_prefix(POSITION_PREFIX.as_bytes())
            .and_then(|value| std::str::from_utf8(value).ok())
            .and_then(|value| value.parse::<f64>().ok())
            .filter(|position| position.is_finite())
            .map(f64::to_bits)
            && self.last_position != Some(position)
        {
            self.advanced = self.last_position.is_some();
            self.last_position = Some(position);
            self.last_progress = Some(now());
        } else if let Some(file_name) = line
            .strip_prefix(FILENAME_PREFIX.as_bytes())
            .and_then(|value| std::str::from_utf8(value).ok())
        {
            let trimmed = file_name.trim();
            if self.file_name.as_deref() != Some(trimmed) {
                self.file_name = Some(trimmed.to_owned());
            }
        } else if let Some(raw_title) = line
            .strip_prefix(TITLE_PREFIX.as_bytes())
            .and_then(|value| std::str::from_utf8(value).ok())
        {
            self.set_title(raw_title);
        } else if self.reports_start {
            self.no_sound_device |= line
                .windows(NO_SOUND_DEVICE.len())
                .any(|part| part == NO_SOUND_DEVICE);
            let message = String::from_utf8_lossy(line);
            let message = message.trim();
            // An observation this did not recognise, such as a position that
            // is not available yet, is not a message.
            if !self.started && !message.is_empty() && !message.starts_with("radio-slate:") {
                self.last_message = Some(message.chars().take(MAX_FAULT_DETAILS).collect());
            }
        } else if let Ok(text) = std::str::from_utf8(line)
            && let Some((key, value)) = text.split_once(':')
        {
            let key = key.trim();
            if key.eq_ignore_ascii_case("StreamTitle") || key.eq_ignore_ascii_case("icy-title") {
                self.set_title(value);
            }
        }
    }
}

/// Longest line of mpv output kept while looking for playback observations.
const MAX_OUTPUT_LINE: u64 = 4096;

/// Keep the start marker, position updates, and live ICY title in piped output.
/// `--no-terminal` would silence those too, so the
/// terminal is kept from input with `--no-input-terminal` instead.
///
/// [`BOUNDED_BACK_BUFFER`] bounds how much played audio mpv retains while keeping
/// timed ICY/HLS metadata updates flowing across track transitions.
fn mpv_args(url: &str, equalizer: EqualizerPreset, volume_percent: u8) -> Vec<String> {
    let mut args = vec![
        "--no-video".to_owned(),
        "--really-quiet".to_owned(),
        "--no-input-terminal".to_owned(),
        // `cplayer` says when there is no sound device or an option is wrong.
        "--msg-level=cplayer=error,term-msg=info,statusline=status".to_owned(),
        format!(
            "--term-status-msg={POSITION_PREFIX}${{=time-pos}}\n{FILENAME_PREFIX}${{filename}}\n{TITLE_PREFIX}${{media-title}}\n"
        ),
        format!("--term-playing-msg={STARTED_MARKER}"),
        BOUNDED_BACK_BUFFER.to_owned(),
        format!("--volume={}", volume_percent.min(100)),
    ];
    args.extend(OWN_OPTIONS.map(str::to_owned));
    #[cfg(any(windows, target_os = "macos"))]
    args.push("--input-media-keys=no".to_owned());
    if let Some(af) = mpv_audio_filter(equalizer) {
        args.push(format!("--af={af}"));
    }
    args.push(url.to_owned());
    args
}

/// Settings that decide whether a stream starts, ends or fails, which this app
/// has to control. The user's `mpv.conf` still applies to everything else,
/// such as the sound device, so `--no-config` is not used. Every option here
/// exists since mpv 0.32: mpv does not start with one that it does not know.
const OWN_OPTIONS: [&str; 9] = [
    // Exit when the stream ends or fails; the app reconnects.
    "--idle=no",
    "--keep-open=no",
    "--loop-file=no",
    "--loop-playlist=no",
    // The app has its own play, mute and window.
    "--pause=no",
    "--mute=no",
    "--force-window=no",
    // Scripts can do any of the above, or show a second set of media controls.
    "--load-scripts=no",
    // Runs yt-dlp on every stream that fails, which only delays the error.
    "--ytdl=no",
];

fn ffplay_args(url: &str, equalizer: EqualizerPreset, volume_percent: u8) -> Vec<String> {
    let mut args: Vec<String> = [
        "-nodisp",
        "-autoexit",
        "-vn",
        "-nostats",
        "-loglevel",
        "info",
        "-volume",
    ]
    .map(str::to_owned)
    .into();
    args.push(volume_percent.min(100).to_string());
    if let Some(filter) = ffplay_audio_filter(equalizer) {
        args.extend(["-af".to_owned(), filter]);
    }
    args.push(url.to_owned());
    args
}

/// mpv defaults to retaining up to 50 MiB of played stream history for seeking.
/// Radio cannot seek, and on an endless stream that buffer grows memory over
/// time. Setting `0` drops timed ICY `StreamTitle` updates after the initial
/// track on mpv 0.42+, so we cap the back buffer to a small 1 MiB window
/// instead while leaving the forward buffer unchanged for network hiccups.
const BOUNDED_BACK_BUFFER: &str = "--demuxer-max-back-bytes=1M";

/// Reads mpv's output until it ends, recording playback observations.
/// Reading to the end keeps mpv from blocking on a full pipe.
fn watch_playback(output: impl Read, observation: &Mutex<PlaybackObservation>) {
    let mut reader = BufReader::new(output);
    let mut line = Vec::new();
    loop {
        line.clear();
        match reader
            .by_ref()
            .take(MAX_OUTPUT_LINE)
            .read_until(b'\n', &mut line)
        {
            Ok(0) | Err(_) => return,
            Ok(_) => {}
        }
        let truncated = line.len() as u64 == MAX_OUTPUT_LINE && !line.ends_with(b"\n");
        recover_lock(observation).observe_line(&line);
        if truncated && discard_until_newline(&mut reader).is_err() {
            return;
        }
    }
}

/// [`watch_playback`], noting when there is nothing left to read.
fn watch_to_end(output: impl Read, observation: &ObservationHandle) {
    watch_playback(output, &observation.state);
    recover_lock(&observation.state).ended = true;
    observation.ended_signal.notify_all();
}

/// Drain the remainder of an overlong line up to and including its trailing
/// newline (or EOF) without buffering it, so the tail is never parsed as a
/// fresh observation line.
fn discard_until_newline(reader: &mut impl BufRead) -> std::io::Result<()> {
    loop {
        let available = match reader.fill_buf() {
            Ok([]) => return Ok(()),
            Ok(buf) => buf,
            Err(err) if err.kind() == std::io::ErrorKind::Interrupted => continue,
            Err(err) => return Err(err),
        };
        if let Some(pos) = available.iter().position(|&byte| byte == b'\n') {
            reader.consume(pos + 1);
            return Ok(());
        }
        let len = available.len();
        reader.consume(len);
    }
}

/// Replay raw player stdout/stderr bytes through [`PlaybackObservation`] and
/// return the final tracked live title, if any.
pub fn observe_playback_output(
    stream_url: &str,
    reports_start: bool,
    input: &[u8],
) -> Option<String> {
    let obs = if reports_start {
        PlaybackObservation::for_mpv(stream_url)
    } else {
        PlaybackObservation::for_ffplay(stream_url)
    };
    let observation = Mutex::new(obs);
    watch_playback(input, &observation);
    recover_lock(&observation).current_title.clone()
}

fn player_command(name: &str) -> std::io::Result<Command> {
    // On Windows, avoid Command's implicit current/executable-directory search
    // and .cmd wrappers.
    #[cfg(any(windows, target_os = "macos"))]
    {
        find_player(name).map(background_command).ok_or_else(|| {
            std::io::Error::new(
                std::io::ErrorKind::NotFound,
                format!("{name} not found on PATH"),
            )
        })
    }
    #[cfg(not(any(windows, target_os = "macos")))]
    Ok(background_command(name))
}

struct ObservationHandle {
    state: Mutex<PlaybackObservation>,
    ended_signal: Condvar,
}

impl ObservationHandle {
    fn new(obs: PlaybackObservation) -> Arc<Self> {
        Arc::new(Self {
            state: Mutex::new(obs),
            ended_signal: Condvar::new(),
        })
    }
}

type SharedObservation = Arc<ObservationHandle>;

struct Spawned {
    child: Child,
    observation: Option<SharedObservation>,
    sound: RunningSound,
}

/// Starts mpv and observes its playback. Falls back to ffplay on spawn failure.
/// With `live_sound`, mpv also listens for sound changes.
fn spawn_player(url: &str, sound: Sound, live_sound: bool) -> Result<Spawned, PlaybackError> {
    let Sound {
        equalizer,
        volume_percent,
    } = sound;
    let endpoint = live_sound.then(Endpoint::create).and_then(|endpoint| {
        endpoint
            .inspect_err(|error| tracing::debug!(%error, "sound changes will restart mpv"))
            .ok()
    });
    let mpv = player_command("mpv").and_then(|mut command| {
        // Older mpv releases put status lines on stderr and the start marker
        // on stdout. A shared pipe keeps both in order for the reader.
        let (output, writer) = pipe()?;
        let child = command
            .args(mpv_args(url, equalizer, volume_percent))
            .args(endpoint.as_ref().map(Endpoint::mpv_arg))
            .stdin(Stdio::null())
            .stdout(writer.try_clone()?)
            .stderr(writer)
            .spawn()?;
        Ok((child, output))
    });

    match mpv {
        Ok((child, output)) => {
            let observation = ObservationHandle::new(PlaybackObservation::for_mpv(url));
            let observed = Arc::clone(&observation);
            let watched = std::thread::Builder::new()
                .name("mpv-output".to_string())
                .spawn(move || watch_to_end(output, &observed))
                .ok();
            // Without its output there is no telling, and so no ceiling.
            Ok(Spawned {
                child,
                observation: watched.map(|_| observation),
                sound: match endpoint {
                    Some(endpoint) => RunningSound::controlled(sound, endpoint),
                    None => RunningSound::fixed(sound),
                },
            })
        }
        Err(mpv_error) => player_command("ffplay")
            .and_then(|mut command| {
                let (output, writer) = pipe()?;
                let child = command
                    .args(ffplay_args(url, equalizer, volume_percent))
                    .stdin(Stdio::null())
                    .stdout(Stdio::null())
                    .stderr(writer)
                    .spawn()?;
                Ok((child, output))
            })
            .map(|(child, output)| {
                let observation = ObservationHandle::new(PlaybackObservation::for_ffplay(url));
                let observed = Arc::clone(&observation);
                let watched = std::thread::Builder::new()
                    .name("ffplay-output".to_string())
                    .spawn(move || watch_to_end(output, &observed))
                    .ok();
                Spawned {
                    child,
                    observation: watched.map(|_| observation),
                    sound: RunningSound::fixed(sound),
                }
            })
            .map_err(|error| {
                PlaybackError::PlayerUnavailable(format!(
                    "Install mpv (recommended) or ffplay and make it available on PATH. mpv: {mpv_error}; ffplay: {error}"
                ))
            }),
    }
}

impl AudioPlayback for HttpAudioPlayer {
    fn play_station(&self, station: &Station) -> Result<(), PlaybackError> {
        self.stop_playback()?;

        let sound = *recover_lock(&self.sound);
        let live_sound = self.live_sound.load(Ordering::Relaxed);
        let spawned = spawn_player(&station.url, sound, live_sound)?;
        let mut inner = recover_lock(&self.inner);
        inner.generation = inner.generation.wrapping_add(1);
        inner.active_child = Some(spawned.child);
        inner.observation = spawned.observation;
        inner.running_sound = Some(spawned.sound);
        inner.started = Some(Instant::now());
        inner.last_exit = None;
        inner.fault_details = None;
        Ok(())
    }

    fn stop_playback(&self) -> Result<(), PlaybackError> {
        let (child, running_sound) = {
            let mut inner = recover_lock(&self.inner);
            inner.generation = inner.generation.wrapping_add(1);
            inner.observation = None;
            (inner.active_child.take(), inner.running_sound.take())
        };
        if let Some(child) = child {
            finish_child(child);
        }
        // Drop after mpv is gone, so it cannot recreate its IPC socket.
        drop(running_sound);
        Ok(())
    }

    fn is_active(&self) -> bool {
        let mut inner = recover_lock(&self.inner);
        let Some(child) = inner.active_child.as_mut() else {
            return false;
        };
        match child.try_wait() {
            Ok(None) => true,
            Ok(Some(status)) => {
                let generation = inner.generation;
                inner.active_child = None;
                let running_sound = inner.running_sound.take();
                let ran = inner
                    .started
                    .take()
                    .map_or(Duration::ZERO, |started| started.elapsed());
                let observation = inner.observation.clone();
                drop(inner);
                drop(running_sound);

                let (seen, message) = Self::final_observation(observation.as_ref());
                let exit = classify(status, ran, seen);
                let fault_details = if let PlayerExit::Unusable(fault) = exit {
                    let details = message.map(|text| sanitize_diagnostic_text(&text));
                    tracing::warn!(%status, ?fault, ?details, "the player cannot play");
                    Some(details)
                } else {
                    None
                };
                let mut inner = recover_lock(&self.inner);
                // Ignore a stale exit if playback was stopped or replaced while
                // waiting for the previous child's output reader to finish.
                if inner.generation == generation {
                    if let Some(details) = fault_details {
                        inner.fault_details = details;
                    }
                    inner.last_exit = Some(exit);
                }
                false
            }
            Err(_) => {
                inner.generation = inner.generation.wrapping_add(1);
                let failed = inner.active_child.take();
                let running_sound = inner.running_sound.take();
                inner.last_exit = Some(PlayerExit::Interrupted);
                drop(inner);
                if let Some(child) = failed {
                    finish_child(child);
                }
                drop(running_sound);
                false
            }
        }
    }

    fn last_exit(&self) -> Option<PlayerExit> {
        recover_lock(&self.inner).last_exit
    }

    fn fault_details(&self) -> Option<String> {
        recover_lock(&self.inner).fault_details.clone()
    }

    fn playback_started(&self) -> Option<bool> {
        recover_lock(&self.inner)
            .observation
            .as_ref()
            .and_then(|observation| {
                let obs = recover_lock(&observation.state);
                obs.reports_start.then_some(obs.started)
            })
    }

    fn last_playback_progress(&self) -> Option<Instant> {
        recover_lock(&self.inner)
            .observation
            .as_ref()
            .and_then(|observation| recover_lock(&observation.state).last_progress)
    }

    fn current_track_raw(&self) -> Option<String> {
        recover_lock(&self.inner)
            .observation
            .as_ref()
            .and_then(|observation| recover_lock(&observation.state).current_title.clone())
    }

    fn track_revision(&self) -> u64 {
        recover_lock(&self.inner)
            .observation
            .as_ref()
            .map_or(0, |observation| {
                recover_lock(&observation.state).title_revision
            })
    }

    fn set_equalizer_preset(&self, preset: EqualizerPreset) {
        self.change_sound(|sound| sound.equalizer = preset);
    }

    fn set_volume_percent(&self, volume_percent: u8) {
        self.change_sound(|sound| sound.volume_percent = volume_percent.min(100));
    }

    fn allow_live_sound(&self) {
        self.live_sound.store(true, Ordering::Relaxed);
    }

    fn sound_is_current(&self) -> bool {
        let sound = *recover_lock(&self.sound);
        recover_lock(&self.inner)
            .running_sound
            .as_ref()
            .is_none_or(|running| running.is(sound))
    }
}

impl Drop for HttpAudioPlayer {
    fn drop(&mut self) {
        let _ = self.stop_playback();
    }
}

#[cfg(test)]
mod tests {
    #[cfg(target_os = "linux")]
    use super::{AudioPlayback, HttpAudioPlayer, finish_child};
    use super::{
        EqualizerPreset, FILENAME_PREFIX, Observed, PLAYED_AFTER, POSITION_PREFIX,
        PlaybackObservation, PlayerExit, PlayerFault, STARTED_MARKER, TITLE_PREFIX, classify,
        classify_exit, ffplay_args, mpv_args, recover_lock, watch_playback,
    };
    #[cfg(target_os = "linux")]
    use std::{fs, process::Command};
    use std::{
        sync::Mutex,
        time::{Duration, Instant},
    };

    fn code(code: u8) -> std::process::ExitStatus {
        #[cfg(unix)]
        {
            use std::os::unix::process::ExitStatusExt;
            std::process::ExitStatus::from_raw(i32::from(code) << 8)
        }
        #[cfg(windows)]
        {
            use std::os::windows::process::ExitStatusExt;
            std::process::ExitStatus::from_raw(u32::from(code))
        }
    }

    #[cfg(target_os = "linux")]
    fn process_state(pid: u32) -> Option<String> {
        let stat = fs::read_to_string(format!("/proc/{pid}/stat")).ok()?;
        let state = stat.rsplit_once(')')?.1.split_whitespace().next()?;
        Some(state.to_string())
    }

    #[cfg(target_os = "linux")]
    fn wait_until(pid: u32, pred: impl Fn(Option<&str>) -> bool) -> Option<String> {
        let deadline = Instant::now() + Duration::from_secs(2);
        loop {
            let state = process_state(pid);
            if pred(state.as_deref()) || Instant::now() >= deadline {
                return state;
            }
            std::thread::sleep(Duration::from_millis(10));
        }
    }

    #[cfg(target_os = "linux")]
    fn adopt_sleep(player: &HttpAudioPlayer, seconds: &str) -> u32 {
        let child = Command::new("sleep")
            .arg(seconds)
            .spawn()
            .expect("sleep child");
        let pid = child.id();
        player.inner.lock().unwrap().active_child.replace(child);
        pid
    }

    #[cfg(target_os = "linux")]
    #[test]
    fn drop_kills_and_reaps_sleep_child() {
        let player = HttpAudioPlayer::new();
        let pid = adopt_sleep(&player, "60");
        assert!(
            process_state(pid).is_some(),
            "sleep child should be alive before drop"
        );

        drop(player);

        let state = wait_until(pid, |state| state.is_none());
        assert!(
            state.is_none(),
            "drop should kill and reap the child, state={state:?}"
        );
    }

    #[cfg(target_os = "linux")]
    #[test]
    fn drop_kills_sleep_child_when_mutex_is_poisoned() {
        let player = HttpAudioPlayer::new();
        let pid = adopt_sleep(&player, "60");

        let panicked = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
            let _guard = player.inner.lock().unwrap();
            panic!("poison the player mutex");
        }));
        assert!(panicked.is_err());
        assert!(player.inner.lock().is_err(), "mutex should be poisoned");

        drop(player);

        let state = wait_until(pid, |state| state.is_none());
        assert!(
            state.is_none(),
            "drop should recover the poisoned mutex and reap the child, state={state:?}"
        );
    }

    #[cfg(target_os = "linux")]
    #[test]
    fn stop_reaps_already_exited_child() {
        let player = HttpAudioPlayer::new();
        let child = Command::new("true").spawn().expect("true child");
        let pid = child.id();
        let state = wait_until(pid, |state| state == Some("Z"));
        assert_eq!(
            state.as_deref(),
            Some("Z"),
            "exited child should be a zombie until it is reaped"
        );
        player.inner.lock().unwrap().active_child.replace(child);

        player.stop_playback().unwrap();

        let state = wait_until(pid, |state| state.is_none());
        assert!(
            state.is_none(),
            "stop should reap an exited child with try_wait, state={state:?}"
        );
    }

    #[cfg(target_os = "linux")]
    #[test]
    fn is_active_reaps_exited_child_and_reports_inactive() {
        let player = HttpAudioPlayer::new();
        let child = Command::new("true").spawn().expect("true child");
        let pid = child.id();
        let state = wait_until(pid, |state| state == Some("Z"));
        assert_eq!(state.as_deref(), Some("Z"));
        player.inner.lock().unwrap().active_child.replace(child);

        assert!(!player.is_active());

        let state = wait_until(pid, |state| state.is_none());
        assert!(state.is_none(), "is_active should reap the zombie");
        assert!(player.inner.lock().unwrap().active_child.is_none());
        // `true` exited at once and successfully: ffplay does that when it
        // cannot open a URL, so it counts as nothing played.
        assert_eq!(player.last_exit(), Some(PlayerExit::Failed));
    }

    #[test]
    #[ignore = "subprocess fixture for drop_closes_live_child_pipe"]
    fn playback_child_fixture() {
        use std::io::Write as _;
        if std::env::var_os("SHOUTKIT_TEST_PLAYBACK_CHILD").as_deref() != Some("1".as_ref()) {
            return;
        }
        // The process is killed by the parent; the finite timeout bounds it
        // even if that parent crashes. No network or audio device is used.
        println!("\n{STARTED_MARKER}");
        std::io::stdout().flush().unwrap();
        std::thread::sleep(std::time::Duration::from_secs(30));
    }

    #[test]
    fn drop_closes_live_child_pipe() -> anyhow::Result<()> {
        use std::{io::BufRead as _, sync::mpsc, time::Duration};

        let player = super::HttpAudioPlayer::new();
        let mut child = super::background_command(std::env::current_exe()?)
            .args([
                "--ignored",
                "--nocapture",
                "--exact",
                "infrastructure::audio_player::tests::playback_child_fixture",
            ])
            .env("SHOUTKIT_TEST_PLAYBACK_CHILD", "1")
            .stdout(std::process::Stdio::piped())
            .spawn()?;
        let stdout = child.stdout.take();
        super::recover_lock(&player.inner)
            .active_child
            .replace(child);
        let stdout = stdout.ok_or_else(|| anyhow::anyhow!("missing fixture stdout"))?;
        let (tx, rx) = mpsc::channel();
        let reader = std::thread::spawn(move || {
            let mut stream = std::io::BufReader::new(stdout);
            let mut line = String::new();
            while stream.read_line(&mut line).is_ok_and(|n| n != 0) {
                if line.trim_end() == STARTED_MARKER {
                    let _ = tx.send(());
                }
                line.clear();
            }
        });
        let timeout = Duration::from_secs(5);
        rx.recv_timeout(timeout)?;
        drop(player);
        assert_eq!(
            rx.recv_timeout(timeout),
            Err(mpsc::RecvTimeoutError::Disconnected)
        );
        reader
            .join()
            .map_err(|_| anyhow::anyhow!("fixture reader panicked"))?;
        Ok(())
    }

    #[test]
    fn classify_exit_reads_codes_and_run_time() {
        let long = PLAYED_AFTER * 2;
        assert_eq!(classify_exit(code(0), long), PlayerExit::Played);
        assert_eq!(classify_exit(code(3), long), PlayerExit::Played);
        assert_eq!(classify_exit(code(0), PLAYED_AFTER / 2), PlayerExit::Failed);
        assert_eq!(classify_exit(code(2), long), PlayerExit::Failed);
        assert_eq!(classify_exit(code(4), long), PlayerExit::Interrupted);
        assert_eq!(classify_exit(code(123), long), PlayerExit::Interrupted);
        #[cfg(unix)]
        {
            use std::os::unix::process::ExitStatusExt;
            let killed = std::process::ExitStatus::from_raw(9);
            assert_eq!(classify_exit(killed, long), PlayerExit::Interrupted);
        }
    }

    #[test]
    fn ffplay_applies_volume_and_equalizer_before_the_url() {
        let url = "https://radio.example/live.mp3";
        let flat = ffplay_args(url, EqualizerPreset::Normal, 40);
        assert!(!flat.contains(&"-af".to_owned()));
        assert!(flat.windows(2).any(|pair| pair == ["-volume", "40"]));

        let bass = ffplay_args(url, EqualizerPreset::BassBoost, 40);
        let at = bass.iter().position(|arg| arg == "-af").unwrap();
        assert!(bass[at + 1].starts_with("equalizer=f=60"));
        assert_eq!(bass.last().unwrap(), url);
    }

    #[test]
    fn mpv_prints_start_and_position_to_its_pipe() {
        let args = mpv_args(
            "https://radio.example/live.mp3",
            EqualizerPreset::Normal,
            70,
        );
        // `--no-terminal` would silence the marker too.
        assert!(!args.iter().any(|arg| arg == "--no-terminal"), "{args:?}");
        for expected in [
            "--really-quiet",
            "--no-input-terminal",
            "--msg-level=cplayer=error,term-msg=info,statusline=status",
            &format!(
                "--term-status-msg={POSITION_PREFIX}${{=time-pos}}\n{FILENAME_PREFIX}${{filename}}\n{TITLE_PREFIX}${{media-title}}\n"
            ),
            &format!("--term-playing-msg={STARTED_MARKER}"),
        ] {
            assert!(
                args.iter().any(|arg| arg == expected),
                "{expected}: {args:?}"
            );
        }
        // Back buffer stays tightly bounded instead of `0` (which breaks live
        // ICY track transitions in mpv) or the 50 MiB default.
        assert!(
            args.iter().any(|arg| arg == "--demuxer-max-back-bytes=1M"),
            "{args:?}"
        );
        // The marker is printed as is: no property expansion.
        assert!(!STARTED_MARKER.contains(['$', '\\']));
        assert_eq!(
            args.last().map(String::as_str),
            Some("https://radio.example/live.mp3")
        );
    }

    #[test]
    fn observe_captures_live_title_and_ignores_stream_url_echo() {
        let mut obs = PlaybackObservation::for_mpv("https://radio.example/live.mp3");
        let now = Instant::now();
        obs.observe(
            format!("{TITLE_PREFIX}https://radio.example/live.mp3\n").as_bytes(),
            now,
        );
        assert_eq!(obs.current_title, None);

        obs.observe(
            format!("{TITLE_PREFIX}Radiohead - Weird Fishes\n").as_bytes(),
            now,
        );
        assert_eq!(
            obs.current_title.as_deref(),
            Some("Radiohead - Weird Fishes")
        );

        obs.observe(format!("{TITLE_PREFIX}   \n").as_bytes(), now);
        assert_eq!(obs.current_title, None);
    }

    #[test]
    fn observe_ignores_mpv_file_name_fallback_title() {
        // Without a title tag, mpv's media-title is its `filename` property:
        // the URL's last path segment with the query, not the whole URL.
        let mut obs =
            PlaybackObservation::for_mpv("https://icecast.example/fip-hifi.aac?auth=abcdef");
        let now = Instant::now();
        for line in mpv_status_lines("fip-hifi.aac?auth=abcdef", "fip-hifi.aac?auth=abcdef") {
            obs.observe(line.as_bytes(), now);
        }
        assert_eq!(obs.current_title, None);

        for line in mpv_status_lines("fip-hifi.aac?auth=abcdef", "Air - La Femme d'Argent") {
            obs.observe(line.as_bytes(), now);
        }
        assert_eq!(
            obs.current_title.as_deref(),
            Some("Air - La Femme d'Argent")
        );
    }

    /// The lines mpv prints for one `--term-status-msg` update.
    fn mpv_status_lines(filename: &str, media_title: &str) -> Vec<String> {
        let message = mpv_args("https://radio.example/", EqualizerPreset::Normal, 70)
            .into_iter()
            .find_map(|arg| arg.strip_prefix("--term-status-msg=").map(str::to_owned))
            .unwrap();
        message
            .replace("${=time-pos}", "1.0")
            .replace("${filename}", filename)
            .replace("${media-title}", media_title)
            .lines()
            .map(|line| format!("{line}\n"))
            .collect()
    }

    #[test]
    fn observe_refreshes_live_title_across_track_transitions() {
        let mut obs = PlaybackObservation::for_mpv("https://radio.example/live.mp3");
        let start = Instant::now();
        obs.observe(format!("{STARTED_MARKER}\n").as_bytes(), start);
        obs.observe(format!("{POSITION_PREFIX}0.10\n").as_bytes(), start);
        obs.observe(
            format!("{TITLE_PREFIX}Radiohead - Weird Fishes\n").as_bytes(),
            start,
        );
        assert_eq!(
            obs.current_title.as_deref(),
            Some("Radiohead - Weird Fishes")
        );

        let second = start + Duration::from_secs(180);
        obs.observe(format!("{POSITION_PREFIX}180.10\n").as_bytes(), second);
        obs.observe(
            format!("{TITLE_PREFIX}Khruangbin - Time (You and I)\n").as_bytes(),
            second,
        );
        assert_eq!(
            obs.current_title.as_deref(),
            Some("Khruangbin - Time (You and I)")
        );

        let third = second + Duration::from_secs(210);
        obs.observe(
            format!("\r\x1b[K{TITLE_PREFIX}Boards of Canada - Roygbiv\n").as_bytes(),
            third,
        );
        assert_eq!(
            obs.current_title.as_deref(),
            Some("Boards of Canada - Roygbiv")
        );
    }

    #[test]
    fn observe_captures_ffplay_icy_stream_title_without_reporting_start() {
        let mut obs = PlaybackObservation::for_ffplay("https://radio.example/live.mp3");
        let now = Instant::now();
        obs.observe(
            b"    StreamTitle     : Khruangbin - Time (You and I)\n",
            now,
        );
        assert!(!obs.reports_start);
        assert_eq!(
            obs.current_title.as_deref(),
            Some("Khruangbin - Time (You and I)")
        );
    }

    #[test]
    fn the_marker_line_and_only_it_means_started() {
        let observation = Mutex::new(PlaybackObservation::default());
        watch_playback(
            &b"[ffmpeg] noise\nradio-slate:playback-started-not\n"[..],
            &observation,
        );
        assert!(!recover_lock(&observation).started);

        let output = format!("noise\r\n{STARTED_MARKER}\nmore\n");
        watch_playback(output.as_bytes(), &observation);
        assert!(recover_lock(&observation).started);
    }

    #[test]
    fn watch_playback_drains_overlong_lines_without_spoofing_markers() {
        let pad = "x".repeat(super::MAX_OUTPUT_LINE as usize);
        let mut mpv_output = String::new();
        mpv_output.push_str(&pad);
        mpv_output.push_str(STARTED_MARKER);
        mpv_output.push('\n');
        mpv_output.push_str(&pad);
        mpv_output.push_str(POSITION_PREFIX);
        mpv_output.push_str("42.0\n");
        mpv_output.push_str(&pad);
        mpv_output.push_str(TITLE_PREFIX);
        mpv_output.push_str("Spoofed - Track\n");

        let mpv_obs = Mutex::new(PlaybackObservation::for_mpv(
            "https://radio.example/live.mp3",
        ));
        watch_playback(mpv_output.as_bytes(), &mpv_obs);
        {
            let guard = recover_lock(&mpv_obs);
            assert!(!guard.started, "overlong line tail must not trigger start");
            assert_eq!(
                guard.last_progress, None,
                "overlong line tail must not update progress"
            );
            assert_eq!(
                guard.current_title, None,
                "overlong line tail must not set title"
            );
        }

        // A line ending on the exact MAX_OUTPUT_LINE boundary must not consume the next line.
        let mut exact_then_real = "y".repeat(super::MAX_OUTPUT_LINE as usize - 1);
        exact_then_real.push('\n');
        exact_then_real.push_str(&format!("{TITLE_PREFIX}Real Artist - Real Song\n"));
        watch_playback(exact_then_real.as_bytes(), &mpv_obs);
        assert_eq!(
            recover_lock(&mpv_obs).current_title.as_deref(),
            Some("Real Artist - Real Song")
        );

        let mut ffplay_output = format!("{pad}StreamTitle: Spoofed - Track\n");
        let ffplay_obs = Mutex::new(PlaybackObservation::for_ffplay(
            "https://radio.example/live.mp3",
        ));
        watch_playback(ffplay_output.as_bytes(), &ffplay_obs);
        assert_eq!(recover_lock(&ffplay_obs).current_title, None);

        ffplay_output.push_str("StreamTitle: Burial - Archangel\n");
        watch_playback(ffplay_output.as_bytes(), &ffplay_obs);
        assert_eq!(
            recover_lock(&ffplay_obs).current_title.as_deref(),
            Some("Burial - Archangel")
        );
    }

    #[test]
    fn only_a_finite_changed_position_updates_progress() {
        let mut observation = PlaybackObservation::default();
        let first = Instant::now();
        let later = first + Duration::from_secs(10);
        observation.observe(format!("{POSITION_PREFIX}0.5\r\n").as_bytes(), first);
        for value in ["0.500", "(unavailable)", "NaN", "inf", ""] {
            observation.observe(format!("{POSITION_PREFIX}{value}\n").as_bytes(), later);
            assert_eq!(observation.last_progress, Some(first), "{value}");
        }
        observation.observe(
            format!("\r\x1b[K\x1b[A\r\x1b[K{POSITION_PREFIX}1.25\n").as_bytes(),
            later,
        );
        assert_eq!(observation.last_progress, Some(later));
    }

    #[test]
    fn a_player_known_not_to_have_started_did_not_play() {
        let long = PLAYED_AFTER * 2;
        // mpv given up on after the ceiling, or a stall that ended on its
        // own: it ran long but never started.
        let started = |started| Observed {
            started,
            ..Observed::default()
        };
        assert_eq!(
            classify(code(0), long, started(Some(false))),
            PlayerExit::Failed
        );
        assert_eq!(
            classify(code(0), long, started(Some(true))),
            PlayerExit::Played
        );
        assert_eq!(classify(code(0), long, started(None)), PlayerExit::Played);
        assert_eq!(
            classify(code(4), long, started(Some(false))),
            PlayerExit::Interrupted
        );
    }

    #[test]
    fn a_player_that_cannot_run_is_not_a_failed_stream() {
        let could_not_run = PlayerExit::Unusable(PlayerFault::CouldNotRun);
        let soon = Duration::from_millis(50);
        let mpv = Observed {
            started: Some(false),
            ..Observed::default()
        };
        for status in [1, 126, 127] {
            assert_eq!(classify(code(status), soon, mpv), could_not_run);
        }
        // ffplay ends with 1 for other reasons, and cannot tell if it started.
        assert_eq!(
            classify(code(1), soon, Observed::default()),
            PlayerExit::Failed
        );
        #[cfg(unix)]
        {
            use std::os::unix::process::ExitStatusExt as _;
            let signal = std::process::ExitStatus::from_raw;
            let playing = Observed {
                started: Some(true),
                advanced: true,
                ..mpv
            };
            for crash in [signal_hook::consts::SIGABRT, signal_hook::consts::SIGSEGV] {
                assert_eq!(classify(signal(crash), soon, mpv), could_not_run);
                // A crash in the middle of a station: reconnect.
                assert_eq!(
                    classify(signal(crash), PLAYED_AFTER * 2, playing),
                    PlayerExit::Played
                );
            }
            // macOS kills a program with a bad signature as it starts. Later,
            // or with any other signal, someone stopped the player.
            assert_eq!(classify(signal(9), soon, mpv), could_not_run);
            assert_eq!(
                classify(signal(9), PLAYED_AFTER, mpv),
                PlayerExit::Interrupted
            );
            assert_eq!(classify(signal(15), soon, mpv), PlayerExit::Interrupted);
        }
        #[cfg(windows)]
        {
            use std::os::windows::process::ExitStatusExt as _;
            let status = std::process::ExitStatus::from_raw;
            // STATUS_DLL_NOT_FOUND, then Ctrl-C.
            assert_eq!(classify(status(0xC000_0135), soon, mpv), could_not_run);
            assert_ne!(classify(status(0xC000_013A), soon, mpv), could_not_run);
        }
    }

    #[test]
    fn a_lost_sound_device_ends_only_a_stream_that_never_played() {
        let observe = |positions: &[&str]| {
            let mut seen = PlaybackObservation::for_mpv("https://radio.example/live.mp3");
            let now = Instant::now();
            seen.observe(format!("{STARTED_MARKER}\n").as_bytes(), now);
            for position in positions {
                seen.observe(format!("{POSITION_PREFIX}{position}\n").as_bytes(), now);
            }
            seen.observe(
                b"Could not open/initialize audio device -> no sound.\n",
                now,
            );
            Observed {
                started: Some(seen.started),
                advanced: seen.advanced,
                no_sound_device: seen.no_sound_device,
            }
        };
        let ran = PLAYED_AFTER * 2;
        // mpv reports one position even when it could not play a sound.
        assert_eq!(
            classify(code(2), ran, observe(&["0.000000"])),
            PlayerExit::Unusable(PlayerFault::NoSoundDevice)
        );
        assert_eq!(
            classify(code(2), ran, observe(&["0.000000", "0.250000"])),
            PlayerExit::Played
        );
    }

    #[test]
    fn the_app_and_not_mpv_conf_decides_when_mpv_ends() {
        let args = mpv_args(
            "https://radio.example/live.mp3",
            EqualizerPreset::Normal,
            70,
        );
        for option in super::OWN_OPTIONS {
            assert!(args.iter().any(|arg| arg == option), "{option}: {args:?}");
        }
        // mpv.conf is where people choose their sound device.
        assert!(!args.iter().any(|arg| arg == "--no-config"), "{args:?}");
    }

    #[cfg(target_os = "linux")]
    #[test]
    fn finish_child_kills_live_process() {
        let child = Command::new("sleep")
            .arg("60")
            .spawn()
            .expect("sleep child");
        let pid = child.id();
        assert!(process_state(pid).is_some());

        finish_child(child);

        let state = wait_until(pid, |state| state.is_none());
        assert!(state.is_none(), "finish_child should reap a live child");
    }

    #[cfg(unix)]
    #[test]
    fn stale_exit_does_not_overwrite_newer_playback_state() {
        use std::sync::Arc;

        let mut old_child = std::process::Command::new("sh")
            .args(["-c", "exit 1"])
            .spawn()
            .expect("spawn exited child");
        let deadline = Instant::now() + Duration::from_secs(5);
        while matches!(old_child.try_wait(), Ok(None)) {
            assert!(Instant::now() < deadline, "old child did not exit");
            std::thread::yield_now();
        }

        let mut obs = PlaybackObservation::for_mpv("https://radio.example/old.mp3");
        obs.last_message = Some("old player error".to_owned());
        let old_obs = super::ObservationHandle::new(obs);

        let player = Arc::new(super::HttpAudioPlayer::new());
        {
            let mut inner = recover_lock(&player.inner);
            inner.active_child = Some(old_child);
            inner.observation = Some(Arc::clone(&old_obs));
            inner.started = Some(Instant::now());
        }

        let worker_player = Arc::clone(&player);
        let handle = std::thread::spawn(move || super::AudioPlayback::is_active(&*worker_player));

        // Wait until `is_active` has reaped `old_child` and released `inner`
        // to wait inside `final_observation`.
        let wait_deadline = Instant::now() + Duration::from_secs(5);
        loop {
            if recover_lock(&player.inner).active_child.is_none() {
                break;
            }
            assert!(
                Instant::now() < wait_deadline,
                "is_active did not take old child"
            );
            std::thread::yield_now();
        }

        // Simulate playback being stopped/replaced before the old reader ends.
        super::AudioPlayback::stop_playback(&*player).unwrap();
        {
            let mut inner = recover_lock(&player.inner);
            inner.last_exit = None;
            inner.fault_details = None;
        }

        // Now let `final_observation` finish for the old child.
        {
            let mut state = recover_lock(&old_obs.state);
            state.ended = true;
            old_obs.ended_signal.notify_all();
        }

        assert!(!handle.join().unwrap());
        assert_eq!(super::AudioPlayback::last_exit(&*player), None);
        assert_eq!(super::AudioPlayback::fault_details(&*player), None);
    }
}
