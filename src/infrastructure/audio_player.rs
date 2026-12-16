use std::{
    process::{Child, Command},
    sync::{Mutex, MutexGuard, PoisonError},
};

use crate::domain::{PlaybackError, Station};

pub trait AudioPlayback {
    fn play_station(&self, station: &Station) -> Result<(), PlaybackError>;
    fn stop_playback(&self) -> Result<(), PlaybackError>;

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

fn spawn_player(url: &str) -> Result<Child, PlaybackError> {
    let mpv = Command::new("mpv")
        .args([
            "--no-video",
            "--really-quiet",
            "--no-terminal",
            "--volume=70",
            url,
        ])
        .spawn();

    match mpv {
        Ok(child) => Ok(child),
        Err(_) => Command::new("ffplay")
            .args(["-nodisp", "-autoexit", "-vn", "-loglevel", "quiet", url])
            .spawn()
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

        let child = spawn_player(&station.url)?;
        recover_lock(&self.active_child).replace(child);
        Ok(())
    }

    fn stop_playback(&self) -> Result<(), PlaybackError> {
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
            Ok(Some(_)) => {
                slot.take();
                false
            }
            Err(_) => {
                let failed = slot.take();
                drop(slot);
                if let Some(child) = failed {
                    finish_child(child);
                }
                false
            }
        }
    }
}

impl Drop for HttpAudioPlayer {
    fn drop(&mut self) {
        let _ = self.stop_playback();
    }
}

#[cfg(test)]
mod tests {
    use super::{AudioPlayback, HttpAudioPlayer, finish_child, spawn_reaped};
    use std::fs;
    use std::process::Command;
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
