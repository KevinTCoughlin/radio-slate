use std::{
    io::{BufRead, BufReader, Read},
    process::{Child, Command, ExitStatus, Stdio},
    sync::atomic::{AtomicBool, Ordering},
    sync::{Arc, Mutex, MutexGuard, PoisonError},
    time::{Duration, Instant},
};

use crate::domain::{PlaybackError, Station};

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

    /// Whether the stream given to the running player has started playing:
    /// `None` when the player cannot tell, which leaves it to run as long as
    /// it likes, the behaviour before the start ceiling.
    fn playback_started(&self) -> Option<bool> {
        None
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
    /// Set once the running player says playback started; `None` for a
    /// player that cannot say (ffplay).
    started_flag: Mutex<Option<Arc<AtomicBool>>>,
    started: Mutex<Option<Instant>>,
    last_exit: Mutex<Option<PlayerExit>>,
}

impl HttpAudioPlayer {
    pub fn new() -> Self {
        Self::default()
    }
}

impl Default for HttpAudioPlayer {
    fn default() -> Self {
        Self {
            active_child: Mutex::new(None),
            started_flag: Mutex::new(None),
            started: Mutex::new(None),
            last_exit: Mutex::new(None),
        }
    }
}

fn recover_lock<T>(mutex: &Mutex<T>) -> MutexGuard<'_, T> {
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

/// Spawn a fire-and-forget helper such as `notify-send` and wait for it on
/// a short-lived thread. A dropped [`Child`] is never waited on, so without
/// this each helper stays a zombie until the long-running tray exits.
/// Returns the child's pid, or `None` if it could not be started.
pub(crate) fn spawn_reaped(command: &mut Command) -> Option<u32> {
    let mut child = command.spawn().ok()?;
    let pid = child.id();
    let _ = std::thread::Builder::new()
        .name("child-reaper".to_string())
        .spawn(move || {
            let _ = child.wait();
        });
    Some(pid)
}

/// What mpv prints once playback has started. `--term-playing-msg` expands
/// `${…}` and backslash escapes, so it has neither.
const STARTED_MARKER: &str = "radio-slate:playback-started";

/// Longest line of mpv output kept while looking for the marker.
const MAX_OUTPUT_LINE: u64 = 4096;

/// mpv's arguments: quiet, except for [`STARTED_MARKER`] on stdout once
/// playback starts. `--no-terminal` would silence the marker too, so the
/// terminal is kept from input with `--no-input-terminal` instead.
fn mpv_args(url: &str) -> Vec<String> {
    [
        "--no-video",
        "--really-quiet",
        "--no-input-terminal",
        "--msg-level=term-msg=info",
        &format!("--term-playing-msg={STARTED_MARKER}"),
        "--volume=70",
        url,
    ]
    .map(String::from)
    .to_vec()
}

/// Reads mpv's output until it ends, setting `started` at the marker line.
/// Reading to the end keeps mpv from blocking on a full pipe.
fn watch_for_start(output: impl Read, started: &AtomicBool) {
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
        if line.trim_ascii_end() == STARTED_MARKER.as_bytes() {
            started.store(true, Ordering::SeqCst);
        }
    }
}

/// Starts mpv, or ffplay without it. Returns the child and, for mpv, the
/// flag its output sets once playback starts.
fn spawn_player(url: &str) -> Result<(Child, Option<Arc<AtomicBool>>), PlaybackError> {
    let mpv = Command::new("mpv")
        .args(mpv_args(url))
        .stdin(Stdio::null())
        .stdout(Stdio::piped())
        .stderr(Stdio::null())
        .spawn();

    match mpv {
        Ok(mut child) => {
            let started = Arc::new(AtomicBool::new(false));
            let watched = child.stdout.take().and_then(|stdout| {
                let flag = Arc::clone(&started);
                std::thread::Builder::new()
                    .name("mpv-output".to_string())
                    .spawn(move || watch_for_start(stdout, &flag))
                    .ok()
            });
            // Without its output there is no telling, and so no ceiling.
            Ok((child, watched.map(|_| started)))
        }
        Err(_) => Command::new("ffplay")
            .args(["-nodisp", "-autoexit", "-vn", "-loglevel", "quiet", url])
            .spawn()
            .map(|child| (child, None))
            .map_err(|error| {
                PlaybackError::PlayerUnavailable(format!(
                    "failed to start audio player (mpv/ffplay): {error}"
                ))
            }),
    }
}

impl AudioPlayback for HttpAudioPlayer {
    fn play_station(&self, station: &Station) -> Result<(), PlaybackError> {
        self.stop_playback()?;

        let (child, started) = spawn_player(&station.url)?;
        recover_lock(&self.active_child).replace(child);
        *recover_lock(&self.started_flag) = started;
        recover_lock(&self.started).replace(Instant::now());
        recover_lock(&self.last_exit).take();
        Ok(())
    }

    fn stop_playback(&self) -> Result<(), PlaybackError> {
        recover_lock(&self.started_flag).take();
        let child = recover_lock(&self.active_child).take();
        if let Some(child) = child {
            finish_child(child);
        }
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
                recover_lock(&self.last_exit).replace(PlayerExit::Interrupted);
                false
            }
        }
    }

    fn last_exit(&self) -> Option<PlayerExit> {
        *recover_lock(&self.last_exit)
    }

    fn playback_started(&self) -> Option<bool> {
        recover_lock(&self.started_flag)
            .as_ref()
            .map(|started| started.load(Ordering::SeqCst))
    }
}

impl Drop for HttpAudioPlayer {
    fn drop(&mut self) {
        let _ = self.stop_playback();
    }
}

#[cfg(test)]
mod tests {
    use super::{
        AudioPlayback, HttpAudioPlayer, PLAYED_AFTER, PlayerExit, STARTED_MARKER, classify_exit,
        finish_child, mpv_args, spawn_reaped, watch_for_start,
    };
    use std::fs;
    use std::os::unix::process::ExitStatusExt;
    use std::process::Command;
    use std::sync::atomic::{AtomicBool, Ordering};
    use std::time::{Duration, Instant};

    fn process_state(pid: u32) -> Option<String> {
        let stat = fs::read_to_string(format!("/proc/{pid}/stat")).ok()?;
        let state = stat.rsplit_once(')')?.1.split_whitespace().next()?;
        Some(state.to_string())
    }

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

    fn adopt_sleep(player: &HttpAudioPlayer, seconds: &str) -> u32 {
        let child = Command::new("sleep")
            .arg(seconds)
            .spawn()
            .expect("sleep child");
        let pid = child.id();
        player.active_child.lock().unwrap().replace(child);
        pid
    }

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
    fn classify_exit_reads_codes_and_run_time() {
        let code = |code: i32| std::process::ExitStatus::from_raw(code << 8);
        let long = PLAYED_AFTER * 2;
        assert_eq!(classify_exit(code(0), long), PlayerExit::Played);
        assert_eq!(classify_exit(code(3), long), PlayerExit::Played);
        assert_eq!(classify_exit(code(0), PLAYED_AFTER / 2), PlayerExit::Failed);
        assert_eq!(classify_exit(code(2), long), PlayerExit::Failed);
        assert_eq!(classify_exit(code(4), long), PlayerExit::Interrupted);
        assert_eq!(classify_exit(code(123), long), PlayerExit::Interrupted);
        let killed = std::process::ExitStatus::from_raw(9);
        assert_eq!(classify_exit(killed, long), PlayerExit::Interrupted);
    }

    #[test]
    fn mpv_prints_the_start_marker_and_nothing_else() {
        let args = mpv_args("https://radio.example/live.mp3");
        // `--no-terminal` would silence the marker too.
        assert!(!args.iter().any(|arg| arg == "--no-terminal"), "{args:?}");
        for expected in [
            "--really-quiet",
            "--no-input-terminal",
            "--msg-level=term-msg=info",
            &format!("--term-playing-msg={STARTED_MARKER}"),
        ] {
            assert!(
                args.iter().any(|arg| arg == expected),
                "{expected}: {args:?}"
            );
        }
        // The marker is printed as is: no property expansion.
        assert!(!STARTED_MARKER.contains(['$', '\\']));
        assert_eq!(
            args.last().map(String::as_str),
            Some("https://radio.example/live.mp3")
        );
    }

    #[test]
    fn the_marker_line_and_only_it_means_started() {
        let started = AtomicBool::new(false);
        watch_for_start(
            &b"[ffmpeg] noise\nradio-slate:playback-started-not\n"[..],
            &started,
        );
        assert!(!started.load(Ordering::SeqCst));

        let output = format!("noise\r\n{STARTED_MARKER}\nmore\n");
        watch_for_start(output.as_bytes(), &started);
        assert!(started.load(Ordering::SeqCst));
    }

    #[test]
    fn a_player_known_not_to_have_started_did_not_play() {
        let code = |code: i32| std::process::ExitStatus::from_raw(code << 8);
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

    #[test]
    fn spawn_reaped_does_not_leave_a_zombie() {
        let pid = spawn_reaped(&mut Command::new("true")).expect("true child");

        let state = wait_until(pid, |state| state.is_none());
        assert!(
            state.is_none(),
            "a fire-and-forget child should be reaped, state={state:?}"
        );
    }

    #[test]
    fn spawn_reaped_reports_a_missing_program() {
        assert_eq!(
            spawn_reaped(&mut Command::new("radio-slate-no-such-program")),
            None
        );
    }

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
