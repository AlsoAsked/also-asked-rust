//! A serverless handler: `start_search()` with a short deadline, and the key it made in the response.
//!
//! Run it with `ALSOASKED_API_KEY` set to a sandbox key: `cargo run --example serverless`.

// snippet:start serverless op.startSearch
use std::time::Duration;

use alsoasked::{Client, IdempotencyKey};

#[tokio::main]
async fn main() -> Result<(), Box<dyn std::error::Error>> {
    let api_key = std::env::var("ALSOASKED_API_KEY")?;
    let mut builder = Client::builder(&api_key);
    if let Ok(base_url) = std::env::var("ALSOASKED_BASE_URL")
        && !base_url.is_empty()
    {
        builder = builder.base_url(&base_url);
    }
    // A serverless handler has a short budget: never wait out a long Retry-After.
    let client = builder.max_retry_wait(Duration::ZERO).build()?;
    let key = "serverless-example-request-1".parse::<IdempotencyKey>()?;
    let started = client
        .start_search(["When to plant out broad beans?"])
        .idempotency_key(key.clone())
        .deadline(std::time::Instant::now() + Duration::from_secs(20))
        .await?;
    // The handler queues started.id with the key; the webhook then delivers the result.
    println!("202 {} {}", key.as_str(), started.id);
    Ok(())
}
// snippet:end
