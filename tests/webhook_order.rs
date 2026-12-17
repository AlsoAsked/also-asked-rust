//! The fixed order of webhook verification checks.

use alsoasked::testing::{SAMPLE_WEBHOOK_BODY, sign_webhook_for_testing};
use alsoasked::{ErrorKind, WebhookVerificationReason, verify_webhook};
use jiff::Timestamp;

const KEY: &str = "a-test-signing-key";

fn reason(headers: &http::HeaderMap, body: &[u8]) -> WebhookVerificationReason {
    let Err(error) = verify_webhook(body, headers, KEY) else {
        panic!("the webhook should be refused")
    };
    assert_eq!(error.kind(), ErrorKind::WebhookVerification);
    error
        .reason()
        .unwrap_or_else(|| panic!("the error should carry a reason"))
}

fn headers(timestamp: &str, signature: &str) -> http::HeaderMap {
    let mut map = http::HeaderMap::new();
    let Ok(timestamp) = http::HeaderValue::from_str(timestamp) else {
        panic!("valid timestamp header")
    };
    let Ok(signature) = http::HeaderValue::from_str(signature) else {
        panic!("valid signature header")
    };
    map.insert("X-AlsoAsked-Timestamp", timestamp);
    map.insert("X-AlsoAsked-Signature", signature);
    map
}

#[test]
fn missing_headers_come_first() {
    assert_eq!(
        reason(&http::HeaderMap::new(), SAMPLE_WEBHOOK_BODY.as_bytes()),
        WebhookVerificationReason::MissingHeader
    );
}

#[test]
fn blank_headers_count_as_missing() {
    let body = SAMPLE_WEBHOOK_BODY.as_bytes();
    let blank_timestamp = headers("  \t", &"0".repeat(96));
    assert_eq!(
        reason(&blank_timestamp, body),
        WebhookVerificationReason::MissingHeader
    );
    let blank_signature = headers("1796126400", " \t");
    assert_eq!(
        reason(&blank_signature, body),
        WebhookVerificationReason::MissingHeader
    );
}

#[test]
fn timestamp_format_precedes_signature_format() {
    let headers = headers("not-a-timestamp", "not-a-signature");
    assert_eq!(
        reason(&headers, SAMPLE_WEBHOOK_BODY.as_bytes()),
        WebhookVerificationReason::InvalidTimestamp
    );
}

#[test]
fn signature_format_precedes_tolerance() {
    let stale = Timestamp::now() - jiff::Span::new().seconds(301);
    let headers = headers(&stale.as_second().to_string(), "abcd");
    assert_eq!(
        reason(&headers, SAMPLE_WEBHOOK_BODY.as_bytes()),
        WebhookVerificationReason::InvalidSignatureFormat
    );
}

#[test]
fn tolerance_precedes_the_signature() {
    let stale = Timestamp::now() - jiff::Span::new().seconds(301);
    let wrong_signature = "0".repeat(96);
    let headers = headers(&stale.as_second().to_string(), &wrong_signature);
    assert_eq!(
        reason(&headers, SAMPLE_WEBHOOK_BODY.as_bytes()),
        WebhookVerificationReason::TimestampOutsideTolerance
    );

    let signed = sign_webhook_for_testing(SAMPLE_WEBHOOK_BODY.as_bytes(), KEY, stale);
    assert_eq!(
        reason(&signed, SAMPLE_WEBHOOK_BODY.as_bytes()),
        WebhookVerificationReason::TimestampOutsideTolerance
    );
}

#[test]
fn a_current_bad_signature_is_a_mismatch() {
    let body = SAMPLE_WEBHOOK_BODY.as_bytes();
    let signed = sign_webhook_for_testing(body, KEY, Timestamp::now());
    let mut tampered = body.to_vec();
    tampered.push(b' ');
    assert_eq!(
        reason(&signed, &tampered),
        WebhookVerificationReason::SignatureMismatch
    );
}

#[test]
fn a_current_valid_delivery_verifies() {
    let body = SAMPLE_WEBHOOK_BODY.as_bytes();
    let signed = sign_webhook_for_testing(body, KEY, Timestamp::now());
    let Ok(event) = verify_webhook(body, &signed, KEY) else {
        panic!("the sample delivery should verify")
    };
    let event_id: String = event.event_id;
    assert_eq!(event_id, "k3N8y7xBDvJMlXgy19pzKr14jGZamoQg");
    assert_eq!(event.search.id, "k3N8y7xBDvJMlXgY6JpzKr14jGZamoQg");
}
