//! `SAMPLE_WEBHOOK_BODY` is exactly the conformance suite's sample body (contract v1.3.0,
//! `helpers/sample-webhook-body`), byte for byte.
#![cfg(feature = "webhooks")]

use alsoasked::testing::SAMPLE_WEBHOOK_BODY;

#[test]
fn sample_webhook_body_is_the_suite_body() {
    let suite =
        include_bytes!("../conformance/webhooks/bodies/server-test/full-success-depth-3-v1.1.json");
    assert_eq!(SAMPLE_WEBHOOK_BODY.as_bytes(), suite.as_slice());
}
