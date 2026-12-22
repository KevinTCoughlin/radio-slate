//! Pure sleep-timer countdown state machine using explicit timestamps so tests
//! stay deterministic with zero wall-clock sleeps.

use std::time::{Duration, Instant};

#[derive(Debug, Default, Clone, Copy, PartialEq, Eq)]
pub struct SleepTimer {
    deadline: Option<Instant>,
}

impl SleepTimer {
    pub fn new() -> Self {
        Self::default()
    }

    /// Arm the timer to expire `duration` after `now`. A zero duration cancels.
    pub fn arm(&mut self, duration: Duration, now: Instant) {
        self.deadline = (!duration.is_zero()).then(|| now + duration);
    }

    pub fn cancel(&mut self) {
        self.deadline = None;
    }

    pub fn is_armed(&self) -> bool {
        self.deadline.is_some()
    }

    /// Remaining duration until expiry, or `None` if disarmed.
    pub fn remaining(&self, now: Instant) -> Option<Duration> {
        self.deadline
            .map(|deadline| deadline.saturating_duration_since(now))
    }

    /// Returns `true` once when `now` reaches or passes the deadline, clearing
    /// the timer so callers stop playback exactly once.
    pub fn poll_expired(&mut self, now: Instant) -> bool {
        if let Some(deadline) = self.deadline
            && now >= deadline
        {
            self.deadline = None;
            return true;
        }
        false
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn arms_counts_down_and_fires_once() {
        let start = Instant::now();
        let mut timer = SleepTimer::new();
        assert!(!timer.is_armed());

        timer.arm(Duration::from_secs(900), start);
        assert!(timer.is_armed());
        assert_eq!(
            timer.remaining(start + Duration::from_secs(300)),
            Some(Duration::from_secs(600))
        );
        assert!(!timer.poll_expired(start + Duration::from_secs(899)));
        assert!(timer.poll_expired(start + Duration::from_secs(900)));
        assert!(!timer.is_armed());
        assert!(!timer.poll_expired(start + Duration::from_secs(901)));
    }
}
