//! Verify a webhook's raw bytes and headers, with the key from `ALSOASKED_WEBHOOK_SIGNING_KEY`.
//!
//! Run it with `cargo run --example verify_webhook`.

// snippet:start verify_webhook helper.verifyWebhook
use alsoasked::testing::{SAMPLE_WEBHOOK_BODY, sign_webhook_for_testing};
use alsoasked::{Environment, ErrorKind, verify_webhook};
use jiff::Timestamp;

fn main() -> Result<(), alsoasked::Error> {
    let signing_key = std::env::var("ALSOASKED_WEBHOOK_SIGNING_KEY")
        .expect("set ALSOASKED_WEBHOOK_SIGNING_KEY to your webhook signing key");
    let body = SAMPLE_WEBHOOK_BODY.as_bytes();

    let missing = http::HeaderMap::new();
    match verify_webhook(body, &missing, &signing_key) {
        Ok(_) => {}
        Err(error) if error.kind() == ErrorKind::WebhookVerification => {
            println!(
                "Rejected: {}",
                error.reason().map_or("unknown", |r| r.as_str())
            );
        }
        Err(error) => return Err(error),
    }

    let headers = sign_webhook_for_testing(body, &signing_key, Timestamp::now());
    let event = verify_webhook(body, &headers, &signing_key)?;
    if event.environment != Some(Environment::SANDBOX) {
        println!(
            "Ignored an event from {}",
            event
                .environment
                .as_ref()
                .map_or("another environment", |e| e.as_str())
        );
    }
    println!("Event {} for search {}", event.event_id, event.search.id);
    Ok(())
}
// snippet:end
