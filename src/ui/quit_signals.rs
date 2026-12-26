//! Quit cleanly on `SIGTERM`, `SIGINT` and `SIGHUP`.
//!
//! Without a handler these signals end radio-slate at once: the player is
//! never stopped, so `mpv` is left behind, still playing, with no tray and
//! no MPRIS name to stop it by. `pkill radio-slate`, a session manager's
//! `SIGTERM`, `kill` from a script or a closed terminal all did that. Both
//! entry points now stop the player first and then exit with the usual
//! `128 + signal` status.

use std::sync::Arc;
#[cfg(target_os = "linux")]
use std::sync::atomic::AtomicI32;
use std::sync::atomic::{AtomicBool, AtomicUsize, Ordering};

#[cfg(target_os = "linux")]
use gtk::glib;

/// Hang-up: the terminal `--play` runs in was closed.
pub const SIGHUP: i32 = 1;
/// Interrupt: Ctrl-C, or `kill -INT`.
pub const SIGINT: i32 = 2;
/// Terminate: `kill`, `pkill`, a session manager or systemd.
pub const SIGTERM: i32 = 15;

/// The signals that stop playback and quit.
pub const QUIT_SIGNALS: [i32; 3] = [SIGHUP, SIGINT, SIGTERM];

/// The exit status for a process that quit because of `signal`.
pub fn exit_status(signal: i32) -> i32 {
    128 + signal
}

/// Records the quit signals for a loop that polls [`QuitSignals::received`].
pub struct QuitSignals {
    received: Arc<AtomicUsize>,
    /// Set once nobody polls any more, to give the signals their default
    /// action back. Otherwise they would be ignored from then on.
    abandoned: Arc<AtomicBool>,
}

impl QuitSignals {
    /// Start watching for [`QUIT_SIGNALS`]. Their default action, ending
    /// the process, no longer applies while this is alive.
    pub fn install() -> Self {
        let received = Arc::new(AtomicUsize::new(0));
        let abandoned = Arc::new(AtomicBool::new(false));
        for signal in QUIT_SIGNALS {
            // `nohup` asks for the hang-up to be ignored; keep it that way.
            if signal == SIGHUP && hangup_is_ignored() {
                continue;
            }
            let watched =
                signal_hook::flag::register_conditional_default(signal, Arc::clone(&abandoned))
                    .and_then(|_| {
                        let value = signal.unsigned_abs() as usize;
                        signal_hook::flag::register_usize(signal, Arc::clone(&received), value)
                    });
            if let Err(error) = watched {
                tracing::warn!(%error, signal, "cannot watch for a quit signal");
            }
        }
        Self {
            received,
            abandoned,
        }
    }

    /// The last quit signal received so far, if any. Never blocks.
    pub fn received(&self) -> Option<i32> {
        i32::try_from(self.received.load(Ordering::SeqCst))
            .ok()
            .filter(|&signal| signal != 0)
    }
}

impl Drop for QuitSignals {
    fn drop(&mut self) {
        self.abandoned.store(true, Ordering::SeqCst);
    }
}

/// Whether this process was started with `SIGHUP` ignored, as `nohup` does.
/// Only Linux can tell without unsafe code; elsewhere the answer is no.
fn hangup_is_ignored() -> bool {
    std::fs::read_to_string("/proc/self/status").is_ok_and(|status| ignores_signal(&status, SIGHUP))
}

/// Read the `SigIgn` mask, in hexadecimal, from `/proc/<pid>/status`.
fn ignores_signal(status: &str, signal: i32) -> bool {
    status
        .lines()
        .find_map(|line| line.strip_prefix("SigIgn:"))
        .and_then(|mask| u64::from_str_radix(mask.trim(), 16).ok())
        .is_some_and(|mask| mask >> (signal - 1) & 1 == 1)
}

/// In the tray, quit the GTK main loop on any of [`QUIT_SIGNALS`], so the
/// code after `gtk::main()` stops the player. Returns a cell holding the
/// signal that did it, if one did.
#[cfg(target_os = "linux")]
pub fn quit_gtk_on_signals() -> Arc<AtomicI32> {
    let received = Arc::new(AtomicI32::new(0));
    for signal in QUIT_SIGNALS {
        if signal == SIGHUP && hangup_is_ignored() {
            continue;
        }
        let received = Arc::clone(&received);
        glib::unix_signal_add_local(signal, move || {
            // Only the first signal quits the loop. The source is then
            // removed, so the same signal sent again ends the process as
            // before: a way to force a shutdown that hangs.
            if received
                .compare_exchange(0, signal, Ordering::SeqCst, Ordering::SeqCst)
                .is_ok()
            {
                gtk::main_quit();
            }
            glib::ControlFlow::Break
        });
    }
    received
}

#[cfg(test)]
mod tests {
    use super::{QUIT_SIGNALS, exit_status, ignores_signal};

    #[test]
    fn exit_status_follows_the_shell_convention() {
        assert_eq!(exit_status(super::SIGINT), 130);
        assert_eq!(exit_status(super::SIGTERM), 143);
        assert_eq!(exit_status(super::SIGHUP), 129);
        assert_eq!(QUIT_SIGNALS.len(), 3);
    }

    #[test]
    fn reads_the_ignored_signals() {
        let nohup = "Name:\tx\nSigBlk:\t0000000000000000\nSigIgn:\t0000000000001001\n";
        assert!(ignores_signal(nohup, super::SIGHUP));
        assert!(!ignores_signal(nohup, super::SIGTERM));
        assert!(!ignores_signal("", super::SIGHUP));
    }
}
