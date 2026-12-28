//! Change the sound of a running mpv over its JSON IPC, so that a volume or
//! equalizer change does not have to restart the stream.
//!
//! mpv runs commands for whoever can open its IPC endpoint, and creates the
//! socket readable by everyone. It is therefore kept in a directory of its own
//! that only this user can enter. On Windows mpv itself limits the named pipe
//! to the current user, and the name cannot be guessed.
//!
//! Nothing here is required for playback: when the endpoint cannot be created
//! or mpv does not answer, [`RunningSound::is`] stays `false` for the new
//! settings and the caller restarts the stream instead.

use std::{
    ffi::{OsStr, OsString},
    hash::{BuildHasher, RandomState},
    io::{self, BufRead, BufReader, Read, Write},
    path::{Path, PathBuf},
    sync::{Arc, Condvar, Mutex, mpsc},
    time::{Duration, Instant},
};

use serde::Deserialize;
use serde_json::{Value, json};

use super::recover_lock;
use crate::core::playback::{EqualizerPreset, mpv_audio_filter};

/// mpv opens its endpoint a moment after it starts.
const CONNECT_TIMEOUT: Duration = Duration::from_secs(2);
const CONNECT_RETRY: Duration = Duration::from_millis(10);
/// mpv answers within milliseconds, even while it opens a stream.
const REPLY_TIMEOUT: Duration = Duration::from_secs(1);
/// Longest line read at once. Replies are short; events are skipped.
const MAX_LINE: u64 = 64 * 1024;

/// What a player can be started with, or changed to while it runs.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) struct Sound {
    pub equalizer: EqualizerPreset,
    pub volume_percent: u8,
}

/// Where one mpv process listens. Removed from disk when dropped, because mpv
/// leaves its socket behind.
pub(super) struct Endpoint {
    path: PathBuf,
}

impl Endpoint {
    #[cfg(unix)]
    pub fn create() -> io::Result<Self> {
        let base = std::env::var_os("XDG_RUNTIME_DIR")
            .map(PathBuf::from)
            .filter(|dir| dir.is_absolute() && dir.is_dir())
            .unwrap_or_else(std::env::temp_dir);
        Self::create_in(&base)
    }

    #[cfg(unix)]
    fn create_in(base: &Path) -> io::Result<Self> {
        use std::os::unix::fs::DirBuilderExt as _;

        // Socket paths are limited to about 100 bytes, so keep the name short.
        let dir = base.join(unique_name());
        // Fails if anything has that name already, so nobody can prepare it.
        std::fs::DirBuilder::new().mode(0o700).create(&dir)?;
        Ok(Self {
            path: dir.join("mpv"),
        })
    }

    #[cfg(windows)]
    pub fn create() -> io::Result<Self> {
        Ok(Self {
            path: PathBuf::from(format!(r"\\.\pipe\{}", unique_name())),
        })
    }

    /// The option that makes mpv listen here.
    pub fn mpv_arg(&self) -> OsString {
        let mut arg = OsString::from("--input-ipc-server=");
        arg.push::<&OsStr>(self.path.as_ref());
        arg
    }
}

#[cfg(unix)]
impl Drop for Endpoint {
    fn drop(&mut self) {
        let _ = std::fs::remove_file(&self.path);
        if let Some(dir) = self.path.parent() {
            let _ = std::fs::remove_dir(dir);
        }
    }
}

fn unique_name() -> String {
    // The standard library's only source of randomness.
    format!("radio-slate-{:016x}", RandomState::new().hash_one(()))
}

/// The sound a running player process has, and the way to change it, if any.
/// Drop it after the process has ended, so its socket is removed for good.
pub(super) struct RunningSound {
    /// `None` once a change failed, when it may have been applied in part.
    applied: Arc<Mutex<Option<Sound>>>,
    control: Option<Control>,
}

struct CancelSignal {
    cancelled: Mutex<bool>,
    notify: Condvar,
}

impl CancelSignal {
    fn new() -> Self {
        Self {
            cancelled: Mutex::new(false),
            notify: Condvar::new(),
        }
    }

    fn cancel(&self) {
        *recover_lock(&self.cancelled) = true;
        self.notify.notify_all();
    }

    fn is_cancelled(&self) -> bool {
        *recover_lock(&self.cancelled)
    }

    /// Sleep up to `delay`, waking immediately if cancelled. Returns `true` if cancelled.
    fn wait_for(&self, delay: Duration) -> bool {
        let guard = recover_lock(&self.cancelled);
        if *guard {
            return true;
        }
        let (guard, _) = self
            .notify
            .wait_timeout(guard, delay)
            .unwrap_or_else(std::sync::PoisonError::into_inner);
        *guard
    }
}

struct Control {
    changes: mpsc::Sender<Sound>,
    cancel: Arc<CancelSignal>,
    _endpoint: Endpoint,
}

impl Drop for Control {
    fn drop(&mut self) {
        self.cancel.cancel();
    }
}

impl RunningSound {
    /// A player that keeps the sound it was started with.
    pub fn fixed(sound: Sound) -> Self {
        Self {
            applied: Arc::new(Mutex::new(Some(sound))),
            control: None,
        }
    }

    /// An mpv started with `sound` that listens on `endpoint`.
    pub fn controlled(sound: Sound, endpoint: Endpoint) -> Self {
        let mut running = Self::fixed(sound);
        let (changes, received) = mpsc::channel();
        let cancel = Arc::new(CancelSignal::new());
        let worker_cancel = Arc::clone(&cancel);
        let path = endpoint.path.clone();
        let applied = Arc::clone(&running.applied);
        // The thread ends when `changes` is dropped and `cancel` wakes any
        // in-progress socket connect retry immediately.
        running.control = std::thread::Builder::new()
            .name("mpv-control".to_string())
            .spawn(move || apply_changes(&path, &received, &applied, &worker_cancel))
            .ok()
            .map(|_| Control {
                changes,
                cancel,
                _endpoint: endpoint,
            });
        running
    }

    /// Ask the player to change to `sound`, without waiting for it.
    pub fn change_to(&self, sound: Sound) {
        if let Some(control) = &self.control {
            let _ = control.changes.send(sound);
        }
    }

    /// Whether the player is known to have `sound`.
    pub fn is(&self, sound: Sound) -> bool {
        *recover_lock(&self.applied) == Some(sound)
    }
}

fn apply_changes(
    path: &Path,
    changes: &mpsc::Receiver<Sound>,
    applied: &Mutex<Option<Sound>>,
    cancel: &CancelSignal,
) {
    while let Ok(next) = changes.recv() {
        if cancel.is_cancelled() {
            return;
        }
        // Dragging the volume sends many; only the last one matters.
        let sound = changes.try_iter().last().unwrap_or(next);
        let current = *recover_lock(applied);
        if current == Some(sound) {
            continue;
        }
        // A connection per change: mpv sends events to every open one, and
        // nobody would read them between changes.
        let result =
            connect(path, cancel).and_then(|stream| exchange(&stream, &commands(current, sound)));
        if cancel.is_cancelled() {
            return;
        }
        if let Err(error) = &result {
            tracing::debug!(%error, "mpv did not take a sound change");
        }
        *recover_lock(applied) = result.is_ok().then_some(sound);
    }
}

/// The commands that turn `current` into `sound`; all of them if it is unknown.
fn commands(current: Option<Sound>, sound: Sound) -> Vec<Value> {
    let mut commands = Vec::new();
    if current.is_none_or(|current| current.volume_percent != sound.volume_percent) {
        commands.push(json!(["set_property", "volume", sound.volume_percent]));
    }
    if current.is_none_or(|current| current.equalizer != sound.equalizer) {
        let filter = mpv_audio_filter(sound.equalizer).unwrap_or_default();
        commands.push(json!(["set_property", "af", filter]));
    }
    commands
}

#[cfg(unix)]
type Stream = std::os::unix::net::UnixStream;
/// A pipe opened as a file has no timeouts, but reading it fails as soon as
/// mpv is gone, and mpv is stopped when it does not answer in time.
#[cfg(windows)]
type Stream = std::fs::File;

#[cfg(unix)]
fn open(path: &Path) -> io::Result<Stream> {
    let stream = Stream::connect(path)?;
    stream.set_read_timeout(Some(REPLY_TIMEOUT))?;
    stream.set_write_timeout(Some(REPLY_TIMEOUT))?;
    Ok(stream)
}

#[cfg(windows)]
fn open(path: &Path) -> io::Result<Stream> {
    std::fs::OpenOptions::new()
        .read(true)
        .write(true)
        .open(path)
}

fn connect(path: &Path, cancel: &CancelSignal) -> io::Result<Stream> {
    let deadline = Instant::now() + CONNECT_TIMEOUT;
    loop {
        if cancel.is_cancelled() {
            return Err(io::ErrorKind::Interrupted.into());
        }
        match open(path) {
            Ok(stream) => return Ok(stream),
            Err(err) => {
                let remaining = deadline.saturating_duration_since(Instant::now());
                if remaining.is_zero() {
                    return Err(err);
                }
                if cancel.wait_for(remaining.min(CONNECT_RETRY)) {
                    return Err(io::ErrorKind::Interrupted.into());
                }
            }
        }
    }
}

#[derive(Deserialize)]
struct Reply {
    request_id: Option<u64>,
    error: Option<String>,
}

/// Send `commands` and wait until mpv has confirmed each of them.
fn exchange(mut stream: &Stream, commands: &[Value]) -> io::Result<()> {
    let mut request = Vec::with_capacity(commands.len() * 64);
    for (id, command) in (1_u64..).zip(commands) {
        serde_json::to_writer(
            &mut request,
            &json!({ "command": command, "request_id": id }),
        )
        .map_err(io::Error::other)?;
        request.push(b'\n');
    }
    stream.write_all(&request)?;

    let deadline = Instant::now() + REPLY_TIMEOUT;
    let mut reader = BufReader::new(stream);
    let mut line = Vec::new();
    for (id, command) in (1_u64..).zip(commands) {
        loop {
            line.clear();
            if reader
                .by_ref()
                .take(MAX_LINE)
                .read_until(b'\n', &mut line)?
                == 0
            {
                return Err(io::ErrorKind::UnexpectedEof.into());
            }
            // Events come in between and have no request ID.
            if let Ok(reply) = serde_json::from_slice::<Reply>(&line)
                && reply.request_id == Some(id)
            {
                match reply.error.as_deref() {
                    Some("success") => break,
                    error => {
                        let error = error.unwrap_or("no result");
                        return Err(io::Error::other(format!("{command}: {error}")));
                    }
                }
            }
            if Instant::now() >= deadline {
                return Err(io::ErrorKind::TimedOut.into());
            }
        }
    }
    Ok(())
}

#[cfg(test)]
#[cfg(unix)]
mod tests {
    use super::*;
    use std::os::unix::{fs::PermissionsExt as _, net::UnixListener};

    const QUIET: Sound = Sound {
        equalizer: EqualizerPreset::Normal,
        volume_percent: 20,
    };

    fn wait_for(what: &str, done: impl Fn() -> bool) {
        let deadline = Instant::now() + Duration::from_secs(5);
        while !done() {
            assert!(Instant::now() < deadline, "timed out waiting for {what}");
            std::thread::sleep(Duration::from_millis(5));
        }
    }

    /// Answer every command on `listener` like mpv does, with an event ahead
    /// of each reply, and pass the commands on. `result` decides the reply.
    fn fake_mpv(
        listener: UnixListener,
        result: impl Fn(&Value) -> &'static str + Send + 'static,
    ) -> mpsc::Receiver<Value> {
        let (seen, commands) = mpsc::channel();
        std::thread::spawn(move || {
            for stream in listener.incoming() {
                let stream = stream.unwrap();
                for line in BufReader::new(&stream).lines() {
                    let request: Value = serde_json::from_str(&line.unwrap()).unwrap();
                    let reply = json!({
                        "request_id": request["request_id"],
                        "error": result(&request["command"]),
                    });
                    writeln!(&stream, "{}\n{reply}", json!({"event": "audio-reconfig"})).unwrap();
                    if seen.send(request["command"].clone()).is_err() {
                        return;
                    }
                }
            }
        });
        commands
    }

    #[test]
    fn the_endpoint_is_private_and_removed_when_dropped() {
        let base = tempfile::tempdir().unwrap();
        let endpoint = Endpoint::create_in(base.path()).unwrap();
        let dir = endpoint.path.parent().unwrap().to_owned();
        let mode = std::fs::metadata(&dir).unwrap().permissions().mode();
        assert_eq!(mode & 0o777, 0o700);
        let _listener = UnixListener::bind(&endpoint.path).unwrap();
        assert!(endpoint.path.exists());

        drop(endpoint);
        assert!(!dir.exists());
    }

    #[test]
    fn changes_reach_a_running_mpv_and_send_only_what_differs() {
        let base = tempfile::tempdir().unwrap();
        let endpoint = Endpoint::create_in(base.path()).unwrap();
        let path = endpoint.path.clone();
        let running = RunningSound::controlled(QUIET, endpoint);
        assert!(running.is(QUIET));

        // Asked for before mpv listens, as right after a start.
        let louder = Sound {
            volume_percent: 60,
            ..QUIET
        };
        running.change_to(louder);
        assert!(!running.is(louder));
        std::thread::sleep(CONNECT_RETRY * 3);
        let commands = fake_mpv(UnixListener::bind(path).unwrap(), |_| "success");
        wait_for("the volume", || running.is(louder));
        assert_eq!(
            commands.recv().unwrap(),
            json!(["set_property", "volume", 60])
        );

        let bass = Sound {
            equalizer: EqualizerPreset::BassBoost,
            ..louder
        };
        running.change_to(bass);
        wait_for("the equalizer", || running.is(bass));
        let filter = mpv_audio_filter(EqualizerPreset::BassBoost).unwrap();
        assert_eq!(
            commands.recv().unwrap(),
            json!(["set_property", "af", filter])
        );

        running.change_to(louder);
        wait_for("the flat equalizer", || running.is(louder));
        assert_eq!(commands.recv().unwrap(), json!(["set_property", "af", ""]));
        assert!(commands.try_recv().is_err());
    }

    #[test]
    fn a_refused_change_is_not_taken_as_applied() {
        let base = tempfile::tempdir().unwrap();
        let endpoint = Endpoint::create_in(base.path()).unwrap();
        let listener = UnixListener::bind(&endpoint.path).unwrap();
        let commands = fake_mpv(listener, |command| {
            if command[1] == "af" {
                "unsupported format for accessing property"
            } else {
                "success"
            }
        });
        let running = RunningSound::controlled(QUIET, endpoint);
        let bass = Sound {
            equalizer: EqualizerPreset::BassBoost,
            volume_percent: 60,
        };
        running.change_to(bass);
        // Volume went through and the filter did not: neither sound is known.
        wait_for("the refusal", || !running.is(QUIET));
        assert!(!running.is(bass));
        assert_eq!(commands.recv().unwrap()[1], "volume");
        assert_eq!(commands.recv().unwrap()[1], "af");

        // Not knowing what mpv has, the next change sends everything.
        running.change_to(QUIET);
        assert_eq!(commands.recv().unwrap()[1], "volume");
        assert_eq!(commands.recv().unwrap()[1], "af");
        assert!(!running.is(QUIET));
    }

    #[test]
    fn an_mpv_that_hangs_up_did_not_apply_the_change() {
        let base = tempfile::tempdir().unwrap();
        let endpoint = Endpoint::create_in(base.path()).unwrap();
        let listener = UnixListener::bind(&endpoint.path).unwrap();
        std::thread::spawn(move || listener.incoming().for_each(drop));
        let running = RunningSound::controlled(QUIET, endpoint);
        let louder = Sound {
            volume_percent: 60,
            ..QUIET
        };
        running.change_to(louder);
        wait_for("the failure", || !running.is(QUIET));
        assert!(!running.is(louder));
    }

    #[test]
    fn a_fixed_player_keeps_the_sound_it_started_with() {
        let running = RunningSound::fixed(QUIET);
        let louder = Sound {
            volume_percent: 60,
            ..QUIET
        };
        running.change_to(louder);
        assert!(!running.is(louder));
        assert!(running.is(QUIET));
    }
}
