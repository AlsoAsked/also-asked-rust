//! Webhook verification.

use crate::{Error, WebhookEvent};

/// Verifies a webhook request, then parses its body.
///
/// Pass the raw body bytes exactly as received, never a parsed and re-serialised body, the
/// request's headers, and the webhook signing key, for example from
/// `ALSOASKED_WEBHOOK_SIGNING_KEY`. Call it inside the request handler, then queue the event or its
/// `search.id`, never the raw request: the signature is valid for 300 seconds.
///
/// The checks run in a fixed order: both headers are present, the timestamp is well-formed, the
/// signature is well-formed, the signature matches, the timestamp is within 300 seconds of the
/// local clock, then the body parses. A header value is trimmed of spaces and tabs, and one that is
/// then empty counts as missing.
///
/// # Errors
///
/// - [`ErrorKind::WebhookVerification`](crate::ErrorKind::WebhookVerification), with a
///   [`reason`](Error::reason): answer 401.
/// - [`ErrorKind::WebhookMalformedBody`](crate::ErrorKind::WebhookMalformedBody): authentic but
///   unusable, a body that starts with a UTF-8 byte order mark included; answer 2xx and log it,
///   because a retry sends the same body.
/// - [`ErrorKind::Configuration`](crate::ErrorKind::Configuration): the signing key is empty, or
///   its first or last character is a space or outside printable ASCII. The key is never trimmed.
pub fn verify_webhook(
    raw_body: &[u8],
    headers: &http::HeaderMap,
    signing_key: &str,
) -> Result<WebhookEvent, Error> {
    let _ = (raw_body, headers, signing_key);
    unimplemented!()
}
