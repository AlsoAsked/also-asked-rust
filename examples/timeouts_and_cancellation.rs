//! Bound a call with `request_timeout` and a deadline, and resend with the key made before the call.
//!
//! Run it with `ALSOASKED_API_KEY` set to a sandbox key:
//! `cargo run --example timeouts_and_cancellation`.

// snippet:start timeouts_and_cancellation op.performSearch
use std::time::Duration;

use alsoasked::{Client, ErrorKind};

#[tokio::main]
async fn main() -> Result<(), Box<dyn std::error::Error>> {
    let api_key = std::env::var("ALSOASKED_API_KEY")?;
    let base_url = std::env::var("ALSOASKED_BASE_URL")
        .ok()
        .filter(|value| !value.is_empty());
    let mut builder = Client::builder(&api_key);
    if let Some(base_url) = &base_url {
        builder = builder.base_url(base_url);
    }
    let client = builder.build()?;
    // Created before the call, so it survives a timeout or a cancel.
    let idempotency_key = client.new_idempotency_key();

    // Production: leave request_timeout at its default; 10 ms exercises the timeout path here.
    let mut impatient = Client::builder(&api_key).request_timeout(Duration::from_millis(10));
    if let Some(base_url) = &base_url {
        impatient = impatient.base_url(base_url);
    }
    // Production: leave max_retries at its default; 0 shows both the timeout and the key here.
    let impatient = impatient.max_retries(0).build()?;
    if let Err(error) = impatient.get_account().await
        && error.kind() == ErrorKind::ApiTimeout
    {
        println!("Timed out after {} attempt", error.attempts().unwrap_or(1));
    }
    let terms = ["When to plant out broad beans?"];
    match impatient
        .perform_search(terms)
        .idempotency_key(idempotency_key.clone())
        .await
    {
        Ok(_) => {}
        Err(error) if error.kind() == ErrorKind::SearchOutcomeUnknown => {
            println!(
                "Outcome unknown; the error carries the key: {}",
                error.idempotency_key() == Some(&idempotency_key)
            );
        }
        Err(error) => return Err(error.into()),
    }

    // A deadline cancels a call; it doesn't stop or refund a search, and the key still identifies it.
    let search = client
        .perform_search(terms)
        .idempotency_key(idempotency_key)
        .deadline(std::time::Instant::now() + Duration::from_secs(120))
        .await?;
    let status = search.status.as_ref().map_or("unknown", |s| s.as_str());
    println!("Search {}: {}", search.id, status);
    Ok(())
}
// snippet:end
