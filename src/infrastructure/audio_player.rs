use std::{
    io::{BufRead, BufReader, Read, pipe},
    process::{Child, Command, ExitStatus, Stdio},
    sync::{
        Arc, Mutex, MutexGuard, PoisonError,
        atomic::{AtomicBool, Ordering},
    },
    time::{Duration, Instant},
};

use crate::{
    core::playback::{EqualizerPreset, ffplay_audio_filter, mpv_audio_filter},
    domain::{PlaybackError, Station},
};

use super::mpv_control::{Endpoint, RunningSound, Sound};
use super::process::background_command;
#[cfg(any(windows, target_os = "macos"))]
use super::process::find_player;

/// How a player process that was not stopped by radio-slate ended.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum PlayerExit {
    /// The stream played, then ended or dropped: a reconnect may bring it
    /// back.
    Played,
    /// Nothing played: the stream could not be opened or decoded. A
    /// playlist moves on to its next entry.
    Failed,
    /// Someone else stopped the player (a signal, or mpv's own quit).
    /// Playback stops, as it did before reconnects existed.
    Interrupted,
}

/// A player that ran this long before exiting is taken to have played.
/// mpv and ffplay say little about why they exited (ffplay exits 0 even
/// when it cannot open the URL), so a quick exit counts as a failure.
pub const PLAYED_AFTER: Duration = Duration::from_secs(5);

/// mpv's exit code when none of the files it was given could be played.
const MPV_NOTHING_PLAYED: i32 = 2;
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

/// [`classify_exit`], knowing whether playback had `started`: a player that
/// ran long but never started, such as one stopped at the start ceiling or
/// a stall that ended on its own, did not play.
fn classify(status: ExitStatus, ran: Duration, started: Option<bool>) -> PlayerExit {
    match classify_exit(status, ran) {
        PlayerExit::Played if started == Some(false) => PlayerExit::Failed,
        exit => exit,
    }
}

pub trait AudioPlayback {
    fn play_station(&self, station: &Station) -> Result<(), PlaybackError>;
    fn stop_playback(&self) -> Result<(), PlaybackError>;

    /// Start `station` from `stream_url`: the station's own URL, or one
    /// entry of the playlist it points to. The default plays a copy of the
    /// station with that URL.
    fn play_stream(&self, station: &Station, stream_url: &str) -> Result<(), PlaybackError> {
        if stream_url == station.url {
            return self.play_station(station);
        }
        let mut entry = station.clone();
        entry.url = stream_url.to_string();
        self.play_station(&entry)
    }

    /// How the last player process ended, once [`AudioPlayback::is_active`]
    /// has returned `false` for it. `None` when it is unknown, which the
    /// playback service reads as a stop, the behaviour before reconnects.
    fn last_exit(&self) -> Option<PlayerExit> {
        None
    }

    /// Whether the latest stream started playing. Retain that observation
    /// across a natural exit so recovery can distinguish playback time from
    /// process lifetime. `None` when the player cannot tell.
    fn playback_started(&self) -> Option<bool> {
        None
    }

    /// When the player last reported a change in its playback position.
    /// `None` until a position was reported, or when the player cannot report it.
    fn last_playback_progress(&self) -> Option<Instant> {
        None
    }

    /// The latest raw track title reported by the player (e.g. mpv `media-title`
    /// from ICY metadata). `None` when not available or unsupported.
    fn current_track_raw(&self) -> Option<String> {
        None
    }

    /// Configure the active equalizer preset for subsequent stream launches,
    /// and for the running one when [`AudioPlayback::allow_live_sound`] works.
    fn set_equalizer_preset(&self, _preset: EqualizerPreset) {}

    /// Configure the playback volume percentage (`0..=100`), like
    /// [`AudioPlayback::set_equalizer_preset`].
    fn set_volume_percent(&self, _volume_percent: u8) {}

    /// Open a way to change the sound of players started from now on while
    /// they run. Off by default: only an app with sound controls needs it.
    fn allow_live_sound(&self) {}

    /// Whether the running player, if there is one, has the configured
    /// equalizer and volume. Changes reach it in the background, so give them
    /// a moment; if this is still `false`, only a restart applies them.
    fn sound_is_current(&self) -> bool {
        false
    }

    /// Whether a player process is still running.
    ///
    /// Process-backed players reap an exited child with `try_wait` and return
    /// `false`. The default is `true` so fakes with no child leave the
    /// service's playback state unchanged.
    fn is_active(&self) -> bool {
        true
    }
}

pub struct HttpAudioPlayer {
    active_child: Mutex<Option<Child>>,
    observation: Mutex<Option<SharedObservation>>,
    started: Mutex<Option<Instant>>,
    last_exit: Mutex<Option<PlayerExit>>,
    /// The configured sound, which the running player may not have yet.
    sound: Mutex<Sound>,
    running_sound: Mutex<Option<RunningSound>>,
    live_sound: AtomicBool,
}

impl HttpAudioPlayer {
    pub fn new() -> Self {
        Self::default()
    }

    fn change_sound(&self, change: impl FnOnce(&mut Sound)) {
        let sound = {
            let mut sound = recover_lock(&self.sound);
            change(&mut sound);
            *sound
        };
        if let Some(running) = &*recover_lock(&self.running_sound) {
            running.change_to(sound);
        }
    }
}

impl Default for HttpAudioPlayer {
    fn default() -> Self {
        Self {
            active_child: Mutex::new(None),
            observation: Mutex::new(None),
            started: Mutex::new(None),
            last_exit: Mutex::new(None),
            sound: Mutex::new(Sound {
                equalizer: EqualizerPreset::default(),
                volume_percent: 70,
            }),
            running_sound: Mutex::new(None),
            live_sound: AtomicBool::new(false),
        }
    }
}

pub(super) fn recover_lock<T>(mutex: &Mutex<T>) -> MutexGuard<'_, T> {
    mutex.lock().unwrap_or_else(PoisonError::into_inner)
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

#[derive(Default)]
struct PlaybackObservation {
    reports_start: bool,
    started: bool,
    last_position: Option<u64>,
    last_progress: Option<Instant>,
    stream_url: String,
    current_title: Option<String>,
}

impl PlaybackObservation {
    fn for_mpv(url: &str) -> Self {
        Self {
            reports_start: true,
            stream_url: url.to_owned(),
            ..Self::default()
        }
    }

    fn for_ffplay(url: &str) -> Self {
        Self {
            reports_start: false,
            stream_url: url.to_owned(),
            ..Self::default()
        }
    }

    fn set_title(&mut self, raw_title: &str) {
        let raw_title = raw_title.trim();
        if raw_title.is_empty() || raw_title == self.stream_url {
            self.current_title = None;
        } else if self.current_title.as_deref() != Some(raw_title) {
            self.current_title = Some(raw_title.to_owned());
        }
    }

    fn observe(&mut self, line: &[u8], now: Instant) {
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
            self.last_position = Some(position);
            self.last_progress = Some(now);
        } else if let Some(raw_title) = line
            .strip_prefix(TITLE_PREFIX.as_bytes())
            .and_then(|value| std::str::from_utf8(value).ok())
        {
            self.set_title(raw_title);
        } else if !self.reports_start
            && let Ok(text) = std::str::from_utf8(line)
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
        "--msg-level=term-msg=info,statusline=status".to_owned(),
        format!(
            "--term-status-msg={POSITION_PREFIX}${{=time-pos}}\n{TITLE_PREFIX}${{media-title}}\n"
        ),
        format!("--term-playing-msg={STARTED_MARKER}"),
        BOUNDED_BACK_BUFFER.to_owned(),
        format!("--volume={}", volume_percent.min(100)),
    ];
    if let Some(af) = mpv_audio_filter(equalizer) {
        args.push(format!("--af={af}"));
    }
    args.push(url.to_owned());
    args
}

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
        recover_lock(observation).observe(&line, Instant::now());
        if truncated && discard_until_newline(&mut reader).is_err() {
            return;
        }
    }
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

type SharedObservation = Arc<Mutex<PlaybackObservation>>;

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
            let observation = Arc::new(Mutex::new(PlaybackObservation::for_mpv(url)));
            let observed = Arc::clone(&observation);
            let watched = std::thread::Builder::new()
                .name("mpv-output".to_string())
                .spawn(move || watch_playback(output, &observed))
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
                let observation = Arc::new(Mutex::new(PlaybackObservation::for_ffplay(url)));
                let observed = Arc::clone(&observation);
                let watched = std::thread::Builder::new()
                    .name("ffplay-output".to_string())
                    .spawn(move || watch_playback(output, &observed))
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
        recover_lock(&self.active_child).replace(spawned.child);
        *recover_lock(&self.observation) = spawned.observation;
        recover_lock(&self.running_sound).replace(spawned.sound);
        recover_lock(&self.started).replace(Instant::now());
        recover_lock(&self.last_exit).take();
        Ok(())
    }

    fn stop_playback(&self) -> Result<(), PlaybackError> {
        recover_lock(&self.observation).take();
        let child = recover_lock(&self.active_child).take();
        if let Some(child) = child {
            finish_child(child);
        }
        // After mpv is gone, so it cannot put its socket back.
        recover_lock(&self.running_sound).take();
        Ok(())
    }

    fn is_active(&self) -> bool {
        let mut slot = recover_lock(&self.active_child);
        let Some(child) = slot.as_mut() else {
            return false;
        };
        match child.try_wait() {
            Ok(None) => true,
            Ok(Some(status)) => {
                slot.take();
                drop(slot);
                recover_lock(&self.running_sound).take();
                let ran = recover_lock(&self.started)
                    .take()
                    .map_or(Duration::ZERO, |started| started.elapsed());
                let started = self.playback_started();
                recover_lock(&self.last_exit).replace(classify(status, ran, started));
                false
            }
            Err(_) => {
                let failed = slot.take();
                drop(slot);
                if let Some(child) = failed {
                    finish_child(child);
                }
                recover_lock(&self.running_sound).take();
                recover_lock(&self.last_exit).replace(PlayerExit::Interrupted);
                false
            }
        }
    }

    fn last_exit(&self) -> Option<PlayerExit> {
        *recover_lock(&self.last_exit)
    }

    fn playback_started(&self) -> Option<bool> {
        recover_lock(&self.observation)
            .as_ref()
            .and_then(|observation| {
                let obs = recover_lock(observation);
                obs.reports_start.then_some(obs.started)
            })
    }

    fn last_playback_progress(&self) -> Option<Instant> {
        recover_lock(&self.observation)
            .as_ref()
            .and_then(|observation| recover_lock(observation).last_progress)
    }

    fn current_track_raw(&self) -> Option<String> {
        recover_lock(&self.observation)
            .as_ref()
            .and_then(|observation| recover_lock(observation).current_title.clone())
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
        recover_lock(&self.running_sound)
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
        EqualizerPreset, PLAYED_AFTER, POSITION_PREFIX, PlaybackObservation, PlayerExit,
        STARTED_MARKER, TITLE_PREFIX, classify_exit, ffplay_args, mpv_args, recover_lock,
        watch_playback,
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
        player.active_child.lock().unwrap().replace(child);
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
            let _guard = player.active_child.lock().unwrap();
            panic!("poison the player mutex");
        }));
        assert!(panicked.is_err());
        assert!(
            player.active_child.lock().is_err(),
            "mutex should be poisoned"
        );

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
        player.active_child.lock().unwrap().replace(child);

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
        player.active_child.lock().unwrap().replace(child);

        assert!(!player.is_active());

        let state = wait_until(pid, |state| state.is_none());
        assert!(state.is_none(), "is_active should reap the zombie");
        assert!(player.active_child.lock().unwrap().is_none());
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
        super::recover_lock(&player.active_child).replace(child);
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
            "--msg-level=term-msg=info,statusline=status",
            &format!(
                "--term-status-msg={POSITION_PREFIX}${{=time-pos}}\n{TITLE_PREFIX}${{media-title}}\n"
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
        assert_eq!(
            super::classify(code(0), long, Some(false)),
            PlayerExit::Failed
        );
        assert_eq!(
            super::classify(code(0), long, Some(true)),
            PlayerExit::Played
        );
        assert_eq!(super::classify(code(0), long, None), PlayerExit::Played);
        assert_eq!(
            super::classify(code(4), long, Some(false)),
            PlayerExit::Interrupted
        );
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
}
