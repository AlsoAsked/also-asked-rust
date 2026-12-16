//! `SAMPLE_WEBHOOK_BODY` is exactly the conformance suite's sample body (contract v1.3.0,
//! `helpers/sample-webhook-body`), byte for byte.
#![cfg(feature = "webhooks")]

use std::path::PathBuf;

use alsoasked::testing::SAMPLE_WEBHOOK_BODY;

#[test]
fn sample_webhook_body_is_the_suite_body() {
    let path = PathBuf::from(env!("CARGO_MANIFEST_DIR"))
        .join("conformance/webhooks/bodies/server-test/full-success-depth-3-v1.1.json");
    let suite = match std::fs::read(&path) {
        Ok(bytes) => bytes,
        Err(error) => panic!(
            "{}: {error}; run `git submodule update --init`",
            path.display()
        ),
    };
    assert_eq!(SAMPLE_WEBHOOK_BODY.as_bytes(), suite.as_slice());
}
