//! Resend an ambiguous POST with the same key and inputs after `SearchOutcomeUnknownError`, using
//! `resend` after `perform_search` or `resend_start` after `start_search`.
//!
//! Run it with `ALSOASKED_API_KEY` set to a sandbox key: `cargo run --example safe_resend`.

// snippet:start safe_resend op.performSearch helper.resend helper.resendStart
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
    // Production: leave max_retries at its default; 0 shows the unknown outcome at once.
    let client = builder.max_retries(0).build()?;
    let terms = ["When to plant out broad beans?"];

    let search = match client.perform_search(terms).await {
        Ok(search) => search,
        Err(error) if error.kind() == ErrorKind::SearchOutcomeUnknown => {
            println!("Outcome unknown; resending with the same key");
            // For an unknown outcome from start_search, call
            // client.resend_start(inputs, key.clone()) instead.
            let inputs = error
                .search_inputs()
                .ok_or_else(|| std::io::Error::other("the error didn't carry the search inputs"))?;
            let key = error
                .idempotency_key()
                .ok_or_else(|| std::io::Error::other("the error didn't carry the key"))?;
            if error
                .retry_before()
                .is_some_and(|when| when < jiff::Timestamp::now())
            {
                return Err(error.into());
            }
            client.resend(inputs, key.clone()).await?
        }
        Err(error) => return Err(error.into()),
    };
    let status = search.status.as_ref().map_or("unknown", |s| s.as_str());
    println!("Search {}: {}", search.id, status);
    Ok(())
}
// snippet:end
