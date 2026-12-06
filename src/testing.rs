//! Test helpers: sign a webhook body as AlsoAsked does, to test your own handler.

use jiff::Timestamp;

/// A sample v1.1 webhook body, to sign with [`sign_webhook_for_testing`].
pub const SAMPLE_WEBHOOK_BODY: &str = "";

/// Returns the `X-AlsoAsked-Timestamp` and `X-AlsoAsked-Signature` headers AlsoAsked would send
/// with `raw_body`, signed with `signing_key` at `timestamp`. Use a timestamp more than 300 seconds
/// old to test a stale delivery.
#[must_use]
pub fn sign_webhook_for_testing(
    raw_body: &[u8],
    signing_key: &str,
    timestamp: Timestamp,
) -> http::HeaderMap {
    let _ = (raw_body, signing_key, timestamp);
    unimplemented!()
}
