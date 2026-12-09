//! The limit on the links that open without a confirmation.

use std::collections::{HashMap, VecDeque};
use std::sync::{Mutex, PoisonError};
use std::time::{Duration, Instant};

/// How many links of one host may open without a confirmation in the window.
pub(crate) const MAX_AUTOMATIC_OPENINGS: usize = 3;

/// The sliding window the openings are counted in.
pub(crate) const AUTOMATIC_OPENING_WINDOW: Duration = Duration::from_secs(60);

/// Counts the automatic openings of each host over a sliding window, so that
/// a page cannot probe the instance names of a trusted host faster than the
/// limit. It lives in the daemon: closing the window never resets it.
#[derive(Debug, Default)]
pub(crate) struct DevslotLinkLimiter {
    attempts: Mutex<HashMap<String, VecDeque<Instant>>>,
}

impl DevslotLinkLimiter {
    /// Records an attempt for `host` at `now` and tells whether it is
    /// allowed. A refused attempt is not recorded, so the window empties by
    /// itself. An allowed attempt counts whether its opening succeeds or not.
    pub(crate) fn try_acquire(&self, host: &str, now: Instant) -> bool {
        let mut attempts = self.attempts.lock().unwrap_or_else(PoisonError::into_inner);
        attempts.retain(|_, recent| {
            forget_expired(recent, now);
            !recent.is_empty()
        });
        let recent = attempts.entry(host.to_owned()).or_default();
        if recent.len() >= MAX_AUTOMATIC_OPENINGS {
            return false;
        }
        recent.push_back(now);
        true
    }
}

fn forget_expired(recent: &mut VecDeque<Instant>, now: Instant) {
    while let Some(oldest) = recent.front() {
        if now.saturating_duration_since(*oldest) < AUTOMATIC_OPENING_WINDOW {
            return;
        }
        recent.pop_front();
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const HOST: &str = "nova";
    const OTHER_HOST: &str = "vega";

    #[test]
    fn should_allow_three_attempts_and_refuse_the_fourth_within_the_window() {
        let limiter = DevslotLinkLimiter::default();
        let start = Instant::now();

        let outcomes: Vec<bool> = (0..4)
            .map(|second| limiter.try_acquire(HOST, start + Duration::from_secs(second)))
            .collect();

        assert_eq!(outcomes, [true, true, true, false]);
    }

    #[test]
    fn should_allow_again_when_the_oldest_attempt_leaves_the_window() {
        let limiter = DevslotLinkLimiter::default();
        let start = Instant::now();
        for second in 0..3 {
            limiter.try_acquire(HOST, start + Duration::from_secs(second));
        }

        assert!(limiter.try_acquire(HOST, start + AUTOMATIC_OPENING_WINDOW));
    }

    #[test]
    fn should_not_record_a_refused_attempt() {
        let limiter = DevslotLinkLimiter::default();
        let start = Instant::now();
        for _ in 0..3 {
            limiter.try_acquire(HOST, start);
        }
        limiter.try_acquire(HOST, start + Duration::from_secs(59));

        assert!(limiter.try_acquire(HOST, start + AUTOMATIC_OPENING_WINDOW));
    }

    #[test]
    fn should_count_each_host_on_its_own() {
        let limiter = DevslotLinkLimiter::default();
        let start = Instant::now();
        for _ in 0..3 {
            limiter.try_acquire(HOST, start);
        }

        assert!(limiter.try_acquire(OTHER_HOST, start));
    }
}
