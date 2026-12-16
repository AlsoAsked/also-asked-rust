//! Your own retry loop, with the key created once outside it.
//!
//! Run it with `ALSOASKED_API_KEY` set to a sandbox key: `cargo run --example retry_loop`.

// snippet:start retry_loop op.performSearch
use std::time::Duration;

use alsoasked::{Client, ErrorKind};

#[tokio::main]
async fn main() -> Result<(), Box<dyn std::error::Error>> {
    let api_key = std::env::var("ALSOASKED_API_KEY")?;
    let mut builder = Client::builder(&api_key);
    if let Ok(base_url) = std::env::var("ALSOASKED_BASE_URL")
        && !base_url.is_empty()
    {
        builder = builder.base_url(&base_url);
    }
    // The loop below does the retrying, so the client's own retries are off.
    let client = builder.max_retries(0).build()?;
    let terms = ["When to plant out broad beans?"];
    let idempotency_key = client.new_idempotency_key();

    let mut search = None;
    for attempt in 0_u32..3 {
        match client
            .perform_search(terms)
            .idempotency_key(idempotency_key.clone())
            .await
        {
            Ok(found) => {
                search = Some(found);
                break;
            }
            Err(error) => {
                let unknown = error.kind() == ErrorKind::SearchOutcomeUnknown;
                let retryable = unknown || (error.kind() == ErrorKind::Api && error.is_retryable());
                if attempt == 2 || !retryable {
                    return Err(error.into());
                }
                if unknown {
                    println!(
                        "Attempt {} had an unknown outcome; resending with the same key",
                        attempt + 1
                    );
                } else {
                    println!("Attempt {} failed; retrying", attempt + 1);
                }
                // Production: seconds, not milliseconds.
                tokio::time::sleep(Duration::from_millis(10 * (1_u64 << attempt))).await;
            }
        }
    }
    let search = search.ok_or("the retry loop ended without a search")?;
    let status = search.status.as_ref().map_or("unknown", |s| s.as_str());
    println!("Search {}: {}", search.id, status);
    Ok(())
}
// snippet:end
