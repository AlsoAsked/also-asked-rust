//! Bounds, backoff and the retry policy's classification of one response.

use core::time::Duration;

use crate::defaults::{
    BACKOFF_BASE, BACKOFF_CAP, CONFLICT_INTERVAL_CAP, CONFLICT_MINIMUM_WAIT, RETRY_AFTER_JITTER,
};
/// A bound on the time a call may take, on Tokio's monotonic clock.
#[derive(Clone)]
pub(crate) struct Bound {
    end: tokio::time::Instant,
}

impl Bound {
    /// A bound starting now and lasting `duration`.
    pub(crate) fn new(duration: Duration) -> Self {
        let now = tokio::time::Instant::now();
        // Saturate instead of expiring at once when `now + duration` overflows.
        let end = now
            .checked_add(duration)
            .or_else(|| now.checked_add(Duration::from_secs(100 * 365 * 24 * 60 * 60)))
            .unwrap_or(now);
        Self { end }
    }

    /// The time left, never below zero.
    pub(crate) fn remaining(&self) -> Duration {
        self.end
            .saturating_duration_since(tokio::time::Instant::now())
    }

    /// Whether no time is left.
    pub(crate) fn expired(&self) -> bool {
        self.remaining().is_zero()
    }

    /// The absolute end of the bound on Tokio's clock.
    pub(crate) fn end(&self) -> tokio::time::Instant {
        self.end
    }
}

/// Whether a 5xx status is retried: 525 and 526 are never retried.
pub(crate) const fn is_retryable_server_status(status: u16) -> bool {
    status >= 500 && status <= 599 && status != 525 && status != 526
}

/// A retry's sleep, computed only when the sleep is taken so its jitter draw is taken once.
pub(crate) enum RetryDelay {
    Backoff {
        retry_number: u32,
    },
    RetryAfter {
        delay: Duration,
    },
    Conflict {
        retry_after: Option<Duration>,
        attempt: u32,
    },
}

/// What the policy decides for one response.
pub(crate) enum Action {
    Done,
    Raise,
    Retry {
        delay: RetryDelay,
        ambiguous: bool,
        conflict: bool,
        rate_limited: bool,
    },
}

/// Classifies one response.
pub(crate) struct Classify<'a> {
    pub status: u16,
    pub typed_status: Option<&'a str>,
    pub is_post: bool,
    pub is_poll: bool,
    pub retry_after: Option<Duration>,
    pub retry_number: u32,
    pub conflict_attempt: u32,
    pub max_retry_wait: Duration,
}

pub(crate) fn classify(input: &Classify<'_>) -> Action {
    let Classify {
        status,
        typed_status,
        is_post,
        is_poll,
        retry_after,
        retry_number,
        conflict_attempt,
        max_retry_wait,
    } = *input;
    if (200..300).contains(&status) {
        return Action::Done;
    }
    if (300..400).contains(&status) {
        return Action::Raise;
    }
    if status == 409 && is_post && typed_status == Some("idempotency_key_in_progress") {
        return Action::Retry {
            delay: RetryDelay::Conflict {
                retry_after,
                attempt: conflict_attempt,
            },
            ambiguous: true,
            conflict: true,
            rate_limited: false,
        };
    }
    if status == 429 {
        if !is_poll && retry_after.is_some_and(|delay| delay > max_retry_wait) {
            return Action::Raise;
        }
        let delay = match retry_after {
            Some(delay) => RetryDelay::RetryAfter { delay },
            None => RetryDelay::Backoff { retry_number },
        };
        return Action::Retry {
            delay,
            ambiguous: false,
            conflict: false,
            rate_limited: true,
        };
    }
    if is_retryable_server_status(status) {
        return Action::Retry {
            delay: RetryDelay::Backoff { retry_number },
            ambiguous: is_post && typed_status != Some("internal_server"),
            conflict: false,
            rate_limited: false,
        };
    }
    Action::Raise
}

/// The jittered exponential backoff for a retry, drawing once.
pub(crate) fn backoff(retry_number: u32, draw: f64) -> Duration {
    let exponent = i32::try_from(retry_number.saturating_sub(1)).unwrap_or(i32::MAX);
    let cap = BACKOFF_CAP
        .as_secs_f64()
        .min(BACKOFF_BASE.as_secs_f64() * 2.0_f64.powi(exponent));
    Duration::from_secs_f64(cap * (0.5 + 0.5 * draw))
}

/// A `Retry-After` sleep with uniform positive jitter.
pub(crate) fn retry_after_delay(delay: Duration, draw: f64) -> Duration {
    delay.saturating_add(Duration::from_secs_f64(
        RETRY_AFTER_JITTER.as_secs_f64() * draw,
    ))
}

/// A 409 conflict sleep: the conflict formula plus the `Retry-After` jitter.
pub(crate) fn conflict_delay(retry_after: Option<Duration>, attempt: u32, draw: f64) -> Duration {
    let floor = retry_after
        .unwrap_or(Duration::ZERO)
        .max(CONFLICT_MINIMUM_WAIT);
    let exponent = i32::try_from(attempt.saturating_sub(1)).unwrap_or(i32::MAX);
    let raw = floor.as_secs_f64() * 2.0_f64.powi(exponent);
    let capped = raw.min(CONFLICT_INTERVAL_CAP.as_secs_f64());
    Duration::from_secs_f64(capped).saturating_add(Duration::from_secs_f64(
        RETRY_AFTER_JITTER.as_secs_f64() * draw,
    ))
}

/// Cuts a sleep at the earliest active bound.
pub(crate) fn bounded_delay(delay: Duration, bounds: &[Option<&Bound>]) -> (Duration, bool) {
    let mut remaining: Option<Duration> = None;
    for bound in bounds.iter().flatten() {
        let left = bound.remaining();
        remaining = Some(match remaining {
            Some(current) => current.min(left),
            None => left,
        });
    }
    match remaining {
        Some(left) if delay >= left => (left, true),
        _ => (delay, false),
    }
}

#[cfg(test)]
mod tests {
    use super::Bound;
    use core::time::Duration;

    #[test]
    fn max_duration_saturates_instead_of_expiring() {
        let bound = Bound::new(Duration::MAX);
        assert!(!bound.expired());
        assert!(bound.remaining() > Duration::from_secs(365 * 24 * 60 * 60));
    }
}
