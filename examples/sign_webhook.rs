//! Sign a sample webhook body the way AlsoAsked does, for a test of your handler. No server needed.
//!
//! Run it with `cargo run --example sign_webhook`.

// snippet:start sign_webhook helper.signWebhookForTesting helper.sampleWebhookBody helper.verifyWebhook
use alsoasked::{
    testing::{SAMPLE_WEBHOOK_BODY, sign_webhook_for_testing},
    verify_webhook,
};
use jiff::Timestamp;

fn main() -> Result<(), alsoasked::Error> {
    let body = SAMPLE_WEBHOOK_BODY.as_bytes();
    let headers = sign_webhook_for_testing(body, "a-test-signing-key", Timestamp::now());

    let event = verify_webhook(body, &headers, "a-test-signing-key")?;
    let event_id = event.event_id.as_deref().unwrap_or("none");
    println!("Event {event_id} for search {}", event.search.id);
    Ok(())
}
// snippet:end
