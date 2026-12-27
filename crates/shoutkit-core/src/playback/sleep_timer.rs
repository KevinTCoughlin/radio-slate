//! Sleep-timer countdown state machine with FFI-friendly millisecond methods
//! (`arm_ms`, `remaining_ms`, `poll_expired_ms`) plus `Instant`/`Duration`
//! convenience helpers for native Rust callers.

use std::time::{Duration, Instant};

/// Pure FFI-safe millisecond countdown timer.
#[derive(Debug, Default, Clone, Copy, PartialEq, Eq)]
pub struct SleepTimerMs {
    deadline_ms: Option<u64>,
}

impl SleepTimerMs {
    #[must_use]
    pub fn new() -> Self {
        Self::default()
    }

    pub fn arm(&mut self, duration_ms: u64, now_ms: u64) {
        self.deadline_ms = (duration_ms > 0).then(|| now_ms.saturating_add(duration_ms));
    }

    pub fn cancel(&mut self) {
        self.deadline_ms = None;
    }

    #[must_use]
    pub fn is_armed(&self) -> bool {
        self.deadline_ms.is_some()
    }

    #[must_use]
    pub fn remaining_ms(&self, now_ms: u64) -> Option<u64> {
        self.deadline_ms
            .map(|deadline| deadline.saturating_sub(now_ms))
    }

    pub fn poll_expired(&mut self, now_ms: u64) -> bool {
        if let Some(deadline) = self.deadline_ms
            && now_ms >= deadline
        {
            self.deadline_ms = None;
            return true;
        }
        false
    }
}

/// Monotonic [`Instant`] counterpart to [`SleepTimerMs`] for Rust callers.
#[derive(Debug, Default, Clone, Copy, PartialEq, Eq)]
pub struct SleepTimer {
    deadline: Option<Instant>,
}

impl SleepTimer {
    /// Standard listener sleep timer intervals (in minutes), where `0` disables.
    pub const PRESETS_MINUTES: &[(u64, &str)] = &[
        (0, "Off"),
        (15, "15 min"),
        (30, "30 min"),
        (60, "60 min"),
        (90, "90 min"),
    ];

    #[must_use]
    pub fn next_preset_minutes(current: u64) -> u64 {
        Self::PRESETS_MINUTES
            .iter()
            .position(|&(minutes, _)| minutes == current)
            .and_then(|idx| Self::PRESETS_MINUTES.get(idx + 1))
            .map_or(0, |&(minutes, _)| minutes)
    }

    #[must_use]
    pub fn new() -> Self {
        Self::default()
    }

    /// Arm the timer to expire `duration` after `now`.
    /// A zero duration or an unrepresentable deadline disarms the timer.
    pub fn arm(&mut self, duration: Duration, now: Instant) {
        self.deadline = if duration.is_zero() {
            None
        } else {
            now.checked_add(duration)
        };
    }

    pub fn cancel(&mut self) {
        self.deadline = None;
    }

    #[must_use]
    pub fn is_armed(&self) -> bool {
        self.deadline.is_some()
    }

    /// Remaining duration until expiry, or `None` if disarmed.
    #[must_use]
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

    #[test]
    fn unrepresentable_deadline_disarms_the_timer() {
        let start = Instant::now();
        let mut timer = SleepTimer::new();
        let original_duration = Duration::from_secs(60);
        timer.arm(original_duration, start);
        assert!(timer.is_armed());

        timer.arm(Duration::MAX, start);
        assert_eq!(timer.remaining(start), None);
        assert!(!timer.poll_expired(start + original_duration));
    }

    #[test]
    fn ms_timer_arms_counts_down_and_fires_once() {
        let mut timer = SleepTimerMs::new();
        timer.arm(900_000, 1_000);
        assert!(timer.is_armed());
        assert_eq!(timer.remaining_ms(301_000), Some(600_000));
        assert!(!timer.poll_expired(900_999));
        assert!(timer.poll_expired(901_000));
        assert!(!timer.is_armed());
    }

    #[test]
    fn timer_handles_zero_cancel_rearm_and_u64_max_saturation() {
        let start = Instant::now();
        let mut timer = SleepTimer::new();
        timer.arm(Duration::from_secs(600), start);
        assert!(timer.is_armed());
        // Zero duration cancels rather than immediately expiring later.
        timer.arm(Duration::ZERO, start);
        assert!(!timer.is_armed());

        let mut ms = SleepTimerMs::new();
        ms.arm(u64::MAX, 1_000);
        assert_eq!(ms.remaining_ms(5_000), Some(u64::MAX - 5_000));
        assert!(ms.poll_expired(u64::MAX));
    }
}
