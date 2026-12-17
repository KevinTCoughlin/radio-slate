//! Desktop notifications for Fedora/Linux.
//!
//! A notification is a D-Bus call to the desktop's notification daemon,
//! and a busy or wedged daemon can leave that call waiting. Every
//! notification therefore goes to one worker thread that runs `notify-send`
//! (which gives up on its own after D-Bus's 25 second timeout). While it
//! waits, at most [`QUEUE`] more notifications are kept and the rest are
//! dropped, so the tray's GTK thread never waits on the daemon and a burst
//! of commands cannot pile up processes or threads.
//!
//! Before this, the MPRIS Play and Stop paths called the daemon from the
//! GTK thread with no timeout: one call the daemon never answered froze the
//! menu, the media keys and every MPRIS command, Quit included, for good.
//!
//! All functions silently swallow errors so the rest of the application is
//! unaffected when no notification daemon is running (headless environments,
//! pure-SSH sessions, etc.).

use std::process::{Command, Stdio};
use std::sync::OnceLock;
use std::sync::mpsc::{SyncSender, TrySendError, sync_channel};

const APP_NAME: &str = "radio-slate";
const APP_ICON: &str = "audio-x-generic";

/// Notifications kept while one is being sent; later ones are dropped.
pub const QUEUE: usize = 4;

/// Return the notification body for a "now playing" event.
///
/// Exposed separately so it can be tested without requiring a notification
/// daemon.
pub fn now_playing_body(station_name: &str) -> String {
    format!("Now playing: {station_name}")
}

/// The `notify-send` command for one notification.
fn notify_send(summary: &str, body: &str) -> Command {
    let mut command = Command::new("notify-send");
    command
        .args([
            "--app-name",
            APP_NAME,
            "--icon",
            APP_ICON,
            "--urgency",
            "low",
        ])
        .arg("--")
        .args([summary, body])
        .stdin(Stdio::null())
        .stdout(Stdio::null())
        .stderr(Stdio::null());
    command
}

/// Runs `notify-send` and waits for it, so it is never left a zombie.
fn run_notify_send(summary: &str, body: &str) {
    let _ = notify_send(summary, body).status();
}

/// Sends notifications one at a time on a worker thread of its own.
pub struct Notifier {
    queue: SyncSender<(String, String)>,
}

impl Notifier {
    /// A notifier whose worker calls `send` for each notification. `None`
    /// if the thread cannot be started.
    pub fn new(send: impl Fn(&str, &str) + Send + 'static) -> Option<Self> {
        let (queue, notifications) = sync_channel::<(String, String)>(QUEUE);
        std::thread::Builder::new()
            .name("notifications".to_string())
            .spawn(move || {
                for (summary, body) in notifications {
                    send(&summary, &body);
                }
            })
            .ok()?;
        Some(Self { queue })
    }

    /// Queue a notification without waiting. Returns `false` when it was
    /// dropped because the queue is full.
    pub fn notify(&self, summary: &str, body: &str) -> bool {
        match self.queue.try_send((summary.to_string(), body.to_string())) {
            Ok(()) => true,
            Err(TrySendError::Full(_) | TrySendError::Disconnected(_)) => false,
        }
    }
}

/// Send a desktop notification through `notify-send`, without waiting.
///
/// Silently ignored when `notify-send` or a notification daemon is missing.
pub fn notify(summary: &str, body: &str) {
    static NOTIFIER: OnceLock<Option<Notifier>> = OnceLock::new();
    if let Some(notifier) = NOTIFIER.get_or_init(|| Notifier::new(run_notify_send)) {
        notifier.notify(summary, body);
    }
}

/// Send a "Now playing" desktop notification for the given station.
///
/// Silently ignored when no notification daemon is available.
pub fn send_now_playing(station_name: &str) {
    notify(APP_NAME, &now_playing_body(station_name));
}

/// Send a "Stopped" desktop notification.
///
/// Silently ignored when no notification daemon is available.
pub fn send_stopped() {
    notify(APP_NAME, "Playback stopped");
}

// ---------------------------------------------------------------------------
// Tests
// ---------------------------------------------------------------------------

#[cfg(test)]
mod tests {
    use super::*;
    use std::sync::mpsc::{self, Receiver};
    use std::sync::{Arc, Mutex};
    use std::time::{Duration, Instant};

    #[test]
    fn now_playing_body_contains_station_name() {
        let body = now_playing_body("KEXP");
        assert!(
            body.contains("KEXP"),
            "body should mention the station name"
        );
    }

    #[test]
    fn now_playing_body_is_non_empty_for_empty_station() {
        let body = now_playing_body("");
        assert!(!body.is_empty());
    }

    #[test]
    fn now_playing_body_format_is_stable() {
        assert_eq!(now_playing_body("KEXP"), "Now playing: KEXP");
    }

    #[test]
    fn notify_send_names_the_app_and_ends_options_before_the_text() {
        let command = notify_send("radio-slate", "-- Now playing: -x");
        let args: Vec<_> = command
            .get_args()
            .map(|arg| arg.to_string_lossy().into_owned())
            .collect();
        assert_eq!(command.get_program(), "notify-send");
        assert_eq!(
            args,
            [
                "--app-name",
                "radio-slate",
                "--icon",
                "audio-x-generic",
                "--urgency",
                "low",
                "--",
                "radio-slate",
                "-- Now playing: -x",
            ]
        );
    }

    /// A notifier whose sends wait for `release`, like a daemon that does
    /// not answer, and report each one on the returned receiver.
    fn stuck_notifier() -> (Notifier, mpsc::Sender<()>, Receiver<String>) {
        let (release, released) = mpsc::channel::<()>();
        let released = Arc::new(Mutex::new(released));
        let (sent, sends) = mpsc::channel();
        let notifier = Notifier::new(move |_summary, body| {
            let _ = released.lock().unwrap().recv();
            let _ = sent.send(body.to_string());
        })
        .unwrap();
        (notifier, release, sends)
    }

    #[test]
    fn a_daemon_that_does_not_answer_never_blocks_the_caller() {
        let (notifier, release, sends) = stuck_notifier();

        // The tray's GTK thread under MPRIS spam: hundreds of commands,
        // each with a notification, while the daemon sits on the first.
        let start = Instant::now();
        let queued = (0..300)
            .filter(|i| notifier.notify("radio-slate", &format!("n{i}")))
            .count();
        assert!(
            start.elapsed() < Duration::from_secs(1),
            "notify waited on the daemon: {:?}",
            start.elapsed()
        );
        // One being sent, QUEUE waiting; the rest dropped, not piled up.
        assert!(
            (QUEUE..=QUEUE + 1).contains(&queued),
            "queued {queued} of 300"
        );

        for _ in 0..queued {
            release.send(()).unwrap();
        }
        let delivered: Vec<_> = (0..queued)
            .map(|_| sends.recv_timeout(Duration::from_secs(5)).unwrap())
            .collect();
        assert_eq!(delivered[0], "n0", "kept in order: {delivered:?}");
        assert!(sends.recv_timeout(Duration::from_millis(100)).is_err());
    }

    #[test]
    fn notifications_are_sent_in_order_once_the_daemon_answers() {
        let (notifier, release, sends) = stuck_notifier();
        for body in ["first", "second", "third"] {
            assert!(notifier.notify("radio-slate", body));
        }
        for _ in 0..3 {
            release.send(()).unwrap();
        }
        let delivered: Vec<_> = (0..3)
            .map(|_| sends.recv_timeout(Duration::from_secs(5)).unwrap())
            .collect();
        assert_eq!(delivered, ["first", "second", "third"]);
    }
}
