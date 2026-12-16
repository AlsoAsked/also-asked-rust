//! The SDK's defaults and limits, matching the conformance repo's `contract/defaults.json`.

use core::time::Duration;

/// The crate version in the `User-Agent`.
pub(crate) const VERSION: &str = env!("CARGO_PKG_VERSION");

/// The per-attempt time limit of a synchronous `POST /search`.
pub(crate) const REQUEST_TIMEOUT_SYNC_POST: Duration = Duration::from_secs(130);
/// The per-attempt time limit of every other request.
pub(crate) const REQUEST_TIMEOUT_OTHER: Duration = Duration::from_secs(30);
/// Retries of one request after no response, a 5xx or a 429.
pub(crate) const MAX_RETRIES: u32 = 2;
/// The longest 429 `Retry-After` the SDK sleeps before a retry.
pub(crate) const MAX_RETRY_WAIT: Duration = Duration::from_secs(60);
/// The overall bound of `perform_search` and `wait_for_search`.
pub(crate) const WAIT_TIMEOUT: Duration = Duration::from_secs(1200);
/// The first backoff step.
pub(crate) const BACKOFF_BASE: Duration = Duration::from_secs(1);
/// The largest backoff.
pub(crate) const BACKOFF_CAP: Duration = Duration::from_secs(8);
/// The largest jitter added to a `Retry-After` sleep.
pub(crate) const RETRY_AFTER_JITTER: Duration = Duration::from_secs(1);
/// The floor of a 409 wait.
pub(crate) const CONFLICT_MINIMUM_WAIT: Duration = Duration::from_secs(1);
/// The largest wait between 409 retries.
pub(crate) const CONFLICT_INTERVAL_CAP: Duration = Duration::from_secs(30);
/// How long `start_search` keeps retrying a 409, from the call's start.
pub(crate) const START_SEARCH_CONFLICT_BUDGET: Duration = Duration::from_secs(15);
/// Time without receiving body bytes before a read fails with `ApiTimeout`.
#[cfg(feature = "rustls")]
pub(crate) const BODY_INACTIVITY_LIMIT: Duration = Duration::from_secs(30);
/// How long the server holds a synchronous `POST /search`.
pub(crate) const SERVER_SYNCHRONOUS_WAIT: Duration = Duration::from_secs(90);
/// The margin below the synchronous wait that makes `perform_search` go async first.
pub(crate) const ASYNC_FIRST_MARGIN: Duration = Duration::from_secs(10);
/// Waits before the first polls.
pub(crate) const POLL_GAPS: [Duration; 4] = [
    Duration::from_secs(5),
    Duration::from_secs(10),
    Duration::from_secs(20),
    Duration::from_secs(40),
];
/// Wait between later polls.
pub(crate) const POLL_INTERVAL: Duration = Duration::from_secs(60);
/// The length bound of an error's `body_excerpt`, in code points.
pub(crate) const BODY_EXCERPT_LENGTH: usize = 500;
/// The default body cap of the webhook stream and request forms.
#[cfg(test)]
pub(crate) const WEBHOOK_MAX_BODY_BYTES: u64 = 1_073_741_824;
/// The webhook timestamp tolerance, inclusive and symmetric.
#[cfg(feature = "webhooks")]
pub(crate) const WEBHOOK_TOLERANCE: Duration = Duration::from_secs(300);
/// A search exists under its key for 24 hours from the first request.
pub(crate) const IDEMPOTENCY_KEY_RETENTION: Duration = Duration::from_secs(86_400);
/// The server frees an abandoned key claim after 6 minutes.
pub(crate) const IDEMPOTENCY_KEY_CLAIM_TIMEOUT: Duration = Duration::from_secs(360);
/// The page size `iterate_searches` requests by default.
pub(crate) const ITERATE_SEARCHES_COUNT: i64 = 100;
/// The live API base URL.
pub(crate) const LIVE_BASE_URL: &str = "https://alsoaskedapi.com/v1.1";
/// The sandbox API base URL.
pub(crate) const SANDBOX_BASE_URL: &str = "https://sandbox.alsoaskedapi.com/v1.1";
/// The largest `Retry-After` delay, in seconds: 365 days.
pub(crate) const MAX_RETRY_AFTER_SECONDS: i64 = 31_536_000;
/// Largest integer every language holds exactly: 2^53 - 1.
pub(crate) const MAX_EXACT_INTEGER: i64 = 9_007_199_254_740_991;
/// The last date every language formats, in Unix seconds: 9999-12-31T23:59:59Z.
pub(crate) const MAX_RESET_SECONDS: i64 = 253_402_300_799;
