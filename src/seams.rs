//! Internal seams for the clock, sleep, randomness, key generation, deadlines and the body
//! inactivity limit.
//!
//! Only the transport is public; scenario tests and unit tests replace the rest through this
//! module.

use core::pin::Pin;
use core::time::Duration;
use std::sync::{Arc, OnceLock};
use std::time::Instant;

use jiff::Timestamp;

#[cfg(feature = "rustls")]
use crate::defaults::BODY_INACTIVITY_LIMIT;
use crate::idempotency::IdempotencyKey;

/// The wall-clock seam.
pub(crate) type NowFn = Arc<dyn Fn() -> Timestamp + Send + Sync>;
/// The monotonic-clock seam, in time since the process started (or the virtual scenario start).
pub(crate) type MonoFn = Arc<dyn Fn() -> Duration + Send + Sync>;
/// The sleep seam.
pub(crate) type SleepFn =
    Arc<dyn Fn(Duration) -> Pin<Box<dyn Future<Output = ()> + Send>> + Send + Sync>;
/// The randomness seam, for jitter: a uniform value in `[0, 1)`.
pub(crate) type RandomFn = Arc<dyn Fn() -> f64 + Send + Sync>;
/// The idempotency-key generation seam.
pub(crate) type KeyFn = Arc<dyn Fn() -> IdempotencyKey + Send + Sync>;
/// Converts an absolute `Instant` deadline to the time left.
pub(crate) type DeadlineRemainingFn = Arc<dyn Fn(Instant) -> Duration + Send + Sync>;
/// Waits until the absolute monotonic time `end`, on the seam's clock.
pub(crate) type WaitUntilFn =
    Arc<dyn Fn(Duration) -> Pin<Box<dyn Future<Output = ()> + Send>> + Send + Sync>;

/// The internal seams a client uses.
#[derive(Clone)]
pub(crate) struct Seams {
    pub now: NowFn,
    pub mono: MonoFn,
    pub sleep: SleepFn,
    pub random: RandomFn,
    pub key: KeyFn,
    #[cfg(feature = "rustls")]
    pub body_inactivity_limit: Duration,
    pub deadline_remaining: DeadlineRemainingFn,
    pub wait_until: WaitUntilFn,
}

/// The production monotonic clock: time since the first call.
fn production_mono() -> Duration {
    static BASE: OnceLock<Instant> = OnceLock::new();
    let base = *BASE.get_or_init(Instant::now);
    Instant::now().saturating_duration_since(base)
}

impl Seams {
    /// The production seams.
    pub(crate) fn production() -> Self {
        Self {
            now: Arc::new(Timestamp::now),
            mono: Arc::new(production_mono),
            sleep: Arc::new(|duration| Box::pin(tokio::time::sleep(duration))),
            random: Arc::new(random_unit),
            key: Arc::new(IdempotencyKey::generate),
            #[cfg(feature = "rustls")]
            body_inactivity_limit: BODY_INACTIVITY_LIMIT,
            deadline_remaining: Arc::new(|deadline| {
                deadline.saturating_duration_since(Instant::now())
            }),
            wait_until: Arc::new(|end| {
                let remaining = end.saturating_sub(production_mono());
                Box::pin(tokio::time::sleep(remaining))
            }),
        }
    }
}

/// A random value in `[0, 1)` from the operating system's random number generator.
fn random_unit() -> f64 {
    let mut bytes = [0_u8; 8];
    while getrandom::fill(&mut bytes).is_err() {}
    // Use the top 53 bits, so the result is uniform and strictly below 1.
    let value = u64::from_be_bytes(bytes) >> 11;
    let number: f64 = value.to_string().parse().unwrap_or(0.0);
    number / 9_007_199_254_740_992.0
}
