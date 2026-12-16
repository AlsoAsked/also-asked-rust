//! Webhook verification.

use hmac::{Hmac, KeyInit, Mac};
use jiff::Timestamp;
use sha2::Sha384;

use crate::decode::decode_webhook;
use crate::defaults::WEBHOOK_TOLERANCE;
use crate::error::ErrorFields;
use crate::{Error, ErrorKind, WebhookEvent, WebhookVerificationReason};

const TIMESTAMP_HEADER: &str = "X-AlsoAsked-Timestamp";
const SIGNATURE_HEADER: &str = "X-AlsoAsked-Signature";

/// A header value's first comma-separated element, trimmed of spaces and tabs.
fn header_value(headers: &http::HeaderMap, name: &str) -> Option<String> {
    let value = headers.get_all(name).iter().next()?;
    let text = String::from_utf8_lossy(value.as_bytes());
    let first = text.split(',').next().unwrap_or("");
    let trimmed = first.trim_matches([' ', '\t']);
    if trimmed.is_empty() {
        None
    } else {
        Some(trimmed.to_owned())
    }
}

fn is_hex_96(value: &str) -> bool {
    value.len() == 96 && value.bytes().all(|byte| byte.is_ascii_hexdigit())
}

fn hex_nibble(byte: u8) -> u8 {
    let digit = byte.wrapping_sub(b'0');
    if digit <= 9 {
        digit
    } else {
        (byte | 0x20).wrapping_sub(b'a') + 10
    }
}

fn decode_signature(signature: &str) -> Vec<u8> {
    let bytes = signature.as_bytes();
    let mut out = Vec::with_capacity(48);
    let mut index = 0;
    while index < bytes.len() {
        let high = hex_nibble(bytes.get(index).copied().unwrap_or(0));
        let low = hex_nibble(bytes.get(index + 1).copied().unwrap_or(0));
        out.push((high << 4) | low);
        index += 2;
    }
    out
}

fn mac_update(mac: &mut Hmac<Sha384>, raw_body: &[u8], timestamp: &str) {
    mac.update(raw_body);
    mac.update(b".");
    mac.update(timestamp.as_bytes());
}

/// The lowercase hex HMAC-SHA384 over `body . timestamp`, with the key's characters as bytes.
pub(crate) fn signature_hex(raw_body: &[u8], signing_key: &str, timestamp: &str) -> String {
    let Ok(mut mac) = Hmac::<Sha384>::new_from_slice(signing_key.as_bytes()) else {
        // Note: HMAC accepts keys of every length, so new_from_slice cannot fail
        // coverage: unreachable: HMAC accepts keys of every length, so new_from_slice cannot fail
        return String::new();
    };
    mac_update(&mut mac, raw_body, timestamp);
    let bytes = mac.finalize().into_bytes();
    let mut out = String::with_capacity(96);
    for byte in bytes {
        for nibble in [byte >> 4, byte & 0x0f] {
            let digit = if nibble < 10 {
                b'0' + nibble
            } else {
                b'a' + (nibble - 10)
            };
            out.push(char::from(digit));
        }
    }
    out
}

fn validate_signing_key(signing_key: &str) -> Result<(), Error> {
    let mut chars = signing_key.chars();
    let Some(first) = chars.next() else {
        return Err(Error::configuration("The webhook signing key is empty."));
    };
    let last = signing_key.chars().last().unwrap_or(first);
    let visible = |character: char| ('\u{21}'..='\u{7e}').contains(&character);
    if !visible(first) || !visible(last) {
        return Err(Error::configuration(
            "The webhook signing key must start and end with visible ASCII.",
        ));
    }
    Ok(())
}

fn verification_error(reason: WebhookVerificationReason, message: &str) -> Error {
    Error::with_fields(
        ErrorKind::WebhookVerification,
        message,
        ErrorFields {
            reason: Some(reason),
            retryable: Some(false),
            ..ErrorFields::default()
        },
    )
}

/// Verifies a webhook request, then parses its body, with the given clock.
pub(crate) fn verify_webhook_at(
    raw_body: &[u8],
    headers: &http::HeaderMap,
    signing_key: &str,
    now: Timestamp,
) -> Result<WebhookEvent, Error> {
    validate_signing_key(signing_key)?;
    let timestamp = header_value(headers, TIMESTAMP_HEADER);
    let signature = header_value(headers, SIGNATURE_HEADER);
    let (Some(timestamp), Some(signature)) = (timestamp, signature) else {
        return Err(verification_error(
            WebhookVerificationReason::MissingHeader,
            "The webhook signature or timestamp header is missing.",
        ));
    };
    if timestamp.is_empty()
        || timestamp.len() > 12
        || !timestamp.bytes().all(|byte| byte.is_ascii_digit())
    {
        return Err(verification_error(
            WebhookVerificationReason::InvalidTimestamp,
            "The webhook timestamp header isn't 1 to 12 ASCII digits.",
        ));
    }
    if !is_hex_96(&signature) {
        return Err(verification_error(
            WebhookVerificationReason::InvalidSignatureFormat,
            "The webhook signature header isn't 96 hexadecimal characters.",
        ));
    }
    let expected = decode_signature(&signature);
    let mut mac = Hmac::<Sha384>::new_from_slice(signing_key.as_bytes())
        // coverage: unreachable: HMAC accepts keys of every length, so new_from_slice cannot fail
        .map_err(|_| Error::configuration("The webhook signing key is not a valid HMAC key."))?;
    mac_update(&mut mac, raw_body, &timestamp);
    if mac.verify_slice(&expected).is_err() {
        let message = if is_hex_96(signing_key) {
            "The webhook signature doesn't match the body. The usual cause is a body that was parsed and serialised again: verify the raw request body."
        } else {
            "The webhook signature doesn't match the body, and the signing key doesn't look like a webhook signing key (96 hex characters); this looks like an API key."
        };
        return Err(verification_error(
            WebhookVerificationReason::SignatureMismatch,
            message,
        ));
    }
    let timestamp_seconds: i128 = timestamp.parse::<u64>().map_or(0, i128::from);
    let tolerance_nanos = i128::from(WEBHOOK_TOLERANCE.as_secs()) * 1_000_000_000;
    let difference = now.as_nanosecond() - timestamp_seconds * 1_000_000_000;
    if difference.abs() > tolerance_nanos {
        return Err(verification_error(
            WebhookVerificationReason::TimestampOutsideTolerance,
            "The webhook is authentic but its timestamp is more than 300 seconds old or ahead.",
        ));
    }
    match decode_webhook(raw_body) {
        Ok(event) => Ok(event),
        Err(error) => Err(Error::with_fields(
            ErrorKind::WebhookMalformedBody,
            "The webhook body is authentic but empty, not a JSON object or can't be decoded.",
            ErrorFields {
                retryable: Some(false),
                cause: Some(Box::new(error)),
                ..ErrorFields::default()
            },
        )),
    }
}

/// # Examples
///
/// ```no_run
/// use alsoasked::verify_webhook;
/// # fn main() -> Result<(), alsoasked::Error> {
/// let headers = http::HeaderMap::new();
/// let event = verify_webhook(b"{}", &headers, "a-test-signing-key")?;
/// # let _ = event;
/// # Ok(())
/// # }
/// ```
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
    verify_webhook_at(raw_body, headers, signing_key, Timestamp::now())
}
