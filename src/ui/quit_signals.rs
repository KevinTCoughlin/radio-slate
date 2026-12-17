//! Quit cleanly on `SIGTERM`, `SIGINT` and `SIGHUP`.
//!
//! Without a handler these signals end radio-slate at once: the player is
//! never stopped, so `mpv` is left behind, still playing, with no tray and
//! no MPRIS name to stop it by. `pkill radio-slate`, a session manager's
//! `SIGTERM`, `kill` from a script or a closed terminal all did that. Both
//! entry points now stop the player first and then exit with the usual
//! `128 + signal` status.

use std::sync::Arc;
use std::sync::atomic::{AtomicI32, Ordering};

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

/// Records the quit signals on a GLib context of its own, for a loop that
/// is not GLib's (the `--play` loop polls [`QuitSignals::received`]).
pub struct QuitSignals {
    context: glib::MainContext,
    received: Arc<AtomicI32>,
    sources: Vec<glib::Source>,
}

impl QuitSignals {
    /// Start watching for [`QUIT_SIGNALS`]. Their default action, ending
    /// the process, no longer applies while this is alive.
    pub fn install() -> Self {
        let context = glib::MainContext::new();
        let received = Arc::new(AtomicI32::new(0));
        let sources = QUIT_SIGNALS
            .iter()
            .map(|&signal| {
                let received = Arc::clone(&received);
                let source = glib::unix_signal_source_new(
                    signal,
                    Some("radio-slate-quit"),
                    glib::Priority::DEFAULT,
                    move || {
                        received.store(signal, Ordering::SeqCst);
                        glib::ControlFlow::Continue
                    },
                );
                source.attach(Some(&context));
                source
            })
            .collect();
        Self {
            context,
            received,
            sources,
        }
    }

    /// The first quit signal received so far, if any. Never blocks.
    pub fn received(&self) -> Option<i32> {
        while self.context.iteration(false) {}
        match self.received.load(Ordering::SeqCst) {
            0 => None,
            signal => Some(signal),
        }
    }
}

impl Drop for QuitSignals {
    fn drop(&mut self) {
        for source in &self.sources {
            source.destroy();
        }
    }
}

/// In the tray, quit the GTK main loop on any of [`QUIT_SIGNALS`], so the
/// code after `gtk::main()` stops the player. Returns a cell holding the
/// signal that did it, if one did.
pub fn quit_gtk_on_signals() -> Arc<AtomicI32> {
    let received = Arc::new(AtomicI32::new(0));
    for signal in QUIT_SIGNALS {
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
    use super::{QUIT_SIGNALS, exit_status};

    #[test]
    fn exit_status_follows_the_shell_convention() {
        assert_eq!(exit_status(super::SIGINT), 130);
        assert_eq!(exit_status(super::SIGTERM), 143);
        assert_eq!(exit_status(super::SIGHUP), 129);
        assert_eq!(QUIT_SIGNALS.len(), 3);
    }
}
