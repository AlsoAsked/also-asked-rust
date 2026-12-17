//! Internal seams for randomness, key generation, the body inactivity limit and conformance's
//! virtual wall clock.
//!
//! Shipped code uses Tokio time for every sleep, wait and timeout; only the random draws and
//! generated keys remain injectable, because Tokio time does not replace them.

use core::time::Duration;
#[cfg(test)]
use std::collections::HashMap;
use std::sync::Arc;
#[cfg(test)]
use std::sync::Mutex;

use jiff::Timestamp;

use crate::defaults::BODY_INACTIVITY_LIMIT;
use crate::idempotency::IdempotencyKey;

/// The randomness seam, for jitter: a uniform value in `[0, 1)`.
pub(crate) type RandomFn = Arc<dyn Fn() -> f64 + Send + Sync>;
/// The idempotency-key generation seam.
pub(crate) type KeyFn = Arc<dyn Fn() -> IdempotencyKey + Send + Sync>;
/// The conformance logging seam: called for every diagnostic message.
#[cfg(test)]
pub(crate) type LogFn = Arc<dyn Fn(&str) + Send + Sync>;

/// Conformance's virtual view of Tokio time: a fixed wall-clock start plus elapsed time, and the
/// scenario's timer slack. Tests only; production uses the system wall clock and no overrun.
#[cfg(test)]
#[derive(Clone)]
pub(crate) struct VirtualTime {
    start: Timestamp,
    origin: tokio::time::Instant,
    sleep_overrun: Duration,
    deadlines: Arc<Mutex<HashMap<std::time::Instant, Duration>>>,
}

#[cfg(test)]
impl VirtualTime {
    /// Starts a scenario clock at `start`, with positive sleeps returning `sleep_overrun` late.
    pub(crate) fn new(start: Timestamp, sleep_overrun: Duration) -> Self {
        Self {
            start,
            origin: tokio::time::Instant::now(),
            sleep_overrun,
            deadlines: Arc::new(Mutex::new(HashMap::new())),
        }
    }

    /// The scenario clock's starting wall time.
    pub(crate) fn start(&self) -> Timestamp {
        self.start
    }

    /// The Tokio instant at which the scenario clock started.
    pub(crate) fn origin(&self) -> tokio::time::Instant {
        self.origin
    }

    /// The virtual monotonic time since the scenario started.
    pub(crate) fn elapsed(&self) -> Duration {
        tokio::time::Instant::now().saturating_duration_since(self.origin)
    }

    /// The virtual wall time.
    pub(crate) fn now(&self) -> Timestamp {
        let start_ns = self.start.as_nanosecond();
        let elapsed_ns = i128::try_from(self.elapsed().as_nanos()).unwrap_or(i128::MAX);
        Timestamp::from_nanosecond(start_ns.saturating_add(elapsed_ns))
            .unwrap_or(Timestamp::UNIX_EPOCH)
    }

    /// The configured timer slack for positive sleeps.
    pub(crate) fn sleep_overrun(&self) -> Duration {
        self.sleep_overrun
    }

    /// Records a scenario deadline's exact duration from the call start.
    pub(crate) fn register_deadline(&self, deadline: std::time::Instant, duration: Duration) {
        if let Ok(mut deadlines) = self.deadlines.lock() {
            deadlines.insert(deadline, duration);
        }
    }

    /// The remaining time for a registered deadline, if it is one.
    pub(crate) fn deadline_remaining(&self, deadline: std::time::Instant) -> Option<Duration> {
        self.deadlines
            .lock()
            .ok()
            .and_then(|deadlines| deadlines.get(&deadline).copied())
    }
}

/// The internal seams a client uses.
#[derive(Clone)]
pub(crate) struct Seams {
    pub random: RandomFn,
    pub key: KeyFn,
    pub body_inactivity_limit: Duration,
    #[cfg(test)]
    pub virtual_time: Option<VirtualTime>,
    #[cfg(test)]
    pub log: Option<LogFn>,
}

impl Seams {
    /// The production seams.
    pub(crate) fn production() -> Self {
        Self {
            random: Arc::new(random_unit),
            key: Arc::new(IdempotencyKey::generate),
            body_inactivity_limit: BODY_INACTIVITY_LIMIT,
            #[cfg(test)]
            virtual_time: None,
            #[cfg(test)]
            log: None,
        }
    }

    /// The current wall time: the system clock in production, the scenario clock in conformance.
    #[cfg_attr(
        not(test),
        expect(
            clippy::unused_self,
            reason = "production reads the system clock and has no scenario clock"
        )
    )]
    pub(crate) fn now(&self) -> Timestamp {
        #[cfg(test)]
        if let Some(time) = &self.virtual_time {
            return time.now();
        }
        Timestamp::now()
    }

    /// The time left before `deadline`: a registered conformance deadline's virtual duration, or
    /// the real time left in production.
    #[cfg_attr(
        not(test),
        expect(
            clippy::unused_self,
            reason = "production deadlines use std::time::Instant directly"
        )
    )]
    pub(crate) fn deadline_remaining(&self, deadline: std::time::Instant) -> Duration {
        #[cfg(test)]
        if let Some(time) = &self.virtual_time
            && let Some(remaining) = time.deadline_remaining(deadline)
        {
            return remaining;
        }
        deadline.saturating_duration_since(std::time::Instant::now())
    }

    /// Sleeps for `duration` on Tokio time. In conformance a positive sleep not cut at a
    /// wait/deadline bound returns the scenario's `sleepOverrun` late.
    pub(crate) async fn sleep(&self, duration: Duration, cut: bool) {
        let duration = self.adjusted_sleep(duration, cut);
        tokio::time::sleep(duration).await;
    }

    #[cfg_attr(
        not(test),
        expect(clippy::unused_self, reason = "production has no scenario timer slack")
    )]
    fn adjusted_sleep(&self, duration: Duration, cut: bool) -> Duration {
        #[cfg(test)]
        if let Some(time) = &self.virtual_time
            && !cut
            && !duration.is_zero()
        {
            return duration.saturating_add(time.sleep_overrun());
        }
        let _ = cut;
        duration
    }
}

/// A random value in `[0, 1)` from the operating system's random number generator.
fn random_unit() -> f64 {
    let mut bytes = [0_u8; 8];
    assert!(
        getrandom::fill(&mut bytes).is_ok(),
        "the operating system random source failed"
    );
    // Use 52 random mantissa bits for a uniform value in [0, 1).
    f64::from_bits(0x3ff0_0000_0000_0000 | (u64::from_be_bytes(bytes) >> 12)) - 1.0
}
