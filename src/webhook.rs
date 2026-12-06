//! Webhook verification.

use crate::{Error, WebhookEvent};

/// Verifies a webhook request, then parses its body.
///
/// Pass the raw body bytes exactly as received, never a parsed and re-serialised body, the
/// request's headers, and the webhook signing key, for example from
/// `ALSOASKED_WEBHOOK_SIGNING_KEY`. Call it inside the request handler, then queue the event or its
/// `search.id`, never the raw request: the signature is valid for 300 seconds.
///
/// # Errors
///
/// - [`ErrorKind::WebhookVerification`](crate::ErrorKind::WebhookVerification), with a
///   [`reason`](Error::reason): answer 401.
/// - [`ErrorKind::WebhookMalformedBody`](crate::ErrorKind::WebhookMalformedBody): authentic but
///   unusable; answer 2xx and log it, because a retry sends the same body.
/// - [`ErrorKind::Configuration`](crate::ErrorKind::Configuration): the signing key is blank or has
///   whitespace at either end.
pub fn verify_webhook(
    raw_body: &[u8],
    headers: &http::HeaderMap,
    signing_key: &str,
) -> Result<WebhookEvent, Error> {
    let _ = (raw_body, headers, signing_key);
    unimplemented!()
}
