//! The virtual clock for the in-process conformance pass.

use core::time::Duration;
use std::sync::Mutex;

use jiff::Timestamp;
use tokio::sync::Notify;

use crate::time::parse_rfc3339;

/// A virtual wall clock, monotonic clock and sleep seam for one scenario.
pub(crate) struct VirtualClock {
    inner: Mutex<Inner>,
    notify: Notify,
    sleep_overrun: Duration,
    bound_ends: Mutex<Vec<Duration>>,
    events: Mutex<Vec<(Duration, bool)>>,
}

struct Inner {
    start_ns: i128,
    mono: Duration,
}

impl VirtualClock {
    /// Creates a clock starting at `start` with the given timer slack.
    pub(crate) fn new(start: Timestamp, sleep_overrun: Duration) -> Self {
        Self {
            inner: Mutex::new(Inner {
                start_ns: start.as_nanosecond(),
                mono: Duration::ZERO,
            }),
            notify: Notify::new(),
            sleep_overrun,
            bound_ends: Mutex::new(Vec::new()),
            events: Mutex::new(Vec::new()),
        }
    }

    fn lock(&self) -> std::sync::MutexGuard<'_, Inner> {
        match self.inner.lock() {
            Ok(guard) => guard,
            Err(poisoned) => poisoned.into_inner(),
        }
    }

    fn bound_ends(&self) -> std::sync::MutexGuard<'_, Vec<Duration>> {
        match self.bound_ends.lock() {
            Ok(guard) => guard,
            Err(poisoned) => poisoned.into_inner(),
        }
    }

    fn events(&self) -> std::sync::MutexGuard<'_, Vec<(Duration, bool)>> {
        match self.events.lock() {
            Ok(guard) => guard,
            Err(poisoned) => poisoned.into_inner(),
        }
    }

    /// The current virtual wall time.
    pub(crate) fn now(&self) -> Timestamp {
        let guard = self.lock();
        let mono_ns = i128::try_from(guard.mono.as_nanos()).unwrap_or(i128::MAX);
        Timestamp::from_nanosecond(guard.start_ns + mono_ns).unwrap_or(Timestamp::UNIX_EPOCH)
    }

    /// The current monotonic time since the scenario start.
    pub(crate) fn mono(&self) -> Duration {
        self.lock().mono
    }

    fn advance(&self, delta: Duration) {
        {
            let mut guard = self.lock();
            guard.mono = guard.mono.saturating_add(delta);
        }
        self.notify.notify_waiters();
    }

    /// Jumps the monotonic clock to `target` when `target` is later.
    pub(crate) fn advance_to(&self, target: Duration) {
        let mut guard = self.lock();
        if target > guard.mono {
            guard.mono = target;
            drop(guard);
            self.notify.notify_waiters();
        }
    }

    /// Notes the wait and deadline bounds of the calls about to start.
    pub(crate) fn watch_bounds(&self, durations: &[Duration]) {
        let now = self.mono();
        let mut ends = self.bound_ends();
        for duration in durations {
            ends.push(now.saturating_add(*duration));
        }
    }

    /// Registers a cancellation at an absolute virtual time since the scenario start.
    pub(crate) fn register_event(&self, at: Duration) {
        self.events().push((at, true));
    }

    /// Registers a call bound at an absolute virtual time since the scenario start.
    pub(crate) fn register_bound(&self, at: Duration) {
        self.events().push((at, false));
    }

    /// The next registered event strictly after `now` and no later than `target`, as
    /// `(time, is_cancel)`.
    pub(crate) fn next_event_between(
        &self,
        now: Duration,
        target: Duration,
    ) -> Option<(Duration, bool)> {
        self.events()
            .iter()
            .copied()
            .filter(|(event, _)| *event > now && *event <= target)
            .min_by_key(|(event, _)| *event)
    }

    /// The virtual sleep seam: advances the clock and gives cancellation a chance to fire.
    pub(crate) async fn sleep(&self, duration: Duration) {
        let end = self.mono().saturating_add(duration);
        let cut = !duration.is_zero() && self.bound_ends().contains(&end);
        let total = if duration.is_zero() || cut {
            duration
        } else {
            duration.saturating_add(self.sleep_overrun)
        };
        self.delay(total).await;
    }

    /// Advances by `duration` in one go, or stops at an earlier registered cancellation.
    pub(crate) async fn delay(&self, duration: Duration) {
        let mut remaining = duration;
        loop {
            let now = self.mono();
            let target = now.saturating_add(remaining);
            if let Some((cancel, _)) = self.next_event_between(now, target) {
                self.advance(cancel.saturating_sub(now));
                remaining = target.saturating_sub(cancel);
                tokio::task::yield_now().await;
                if remaining.is_zero() {
                    return;
                }
            } else {
                if !remaining.is_zero() {
                    self.advance(remaining);
                }
                tokio::task::yield_now().await;
                return;
            }
        }
    }

    /// Resolves when the clock reaches `target`.
    pub(crate) async fn wait_cancel(&self, target: Duration) {
        loop {
            let notified = self.notify.notified();
            if self.mono() >= target {
                return;
            }
            notified.await;
        }
    }
}

/// Parses a scenario clock's start time.
pub(crate) fn parse_clock_start(value: Option<&serde_json::Value>) -> Timestamp {
    value
        .and_then(serde_json::Value::as_str)
        .and_then(parse_rfc3339)
        .unwrap_or_else(|| parse_rfc3339("2026-12-01T12:00:00Z").unwrap_or(Timestamp::UNIX_EPOCH))
}
