//! About 1,000 terms in batches: start each batch, wait, and stop at a rate limit longer than the
//! SDK waits out.
//!
//! Run it with `ALSOASKED_API_KEY` set to a sandbox key: `cargo run --example bulk_search`.

// snippet:start bulk_search op.startSearch helper.waitForSearch
use alsoasked::{Client, ErrorKind, Search};

/// Starts one batch; after an unknown outcome, sends it once more with the same key.
async fn start_batch(client: &Client, batch: &[String]) -> Result<Search, alsoasked::Error> {
    match client
        .start_search(batch.iter().cloned())
        .notify_webhooks(false)
        .await
    {
        Ok(search) => Ok(search),
        Err(error) if error.kind() == ErrorKind::SearchOutcomeUnknown => {
            let key = error.idempotency_key().cloned();
            let Some(key) = key else {
                return Err(error);
            };
            client
                .start_search(batch.iter().cloned())
                .notify_webhooks(false)
                .idempotency_key(key)
                .await
        }
        Err(error) => Err(error),
    }
}

#[tokio::main]
async fn main() -> Result<(), alsoasked::Error> {
    let client = Client::from_env()?;
    let terms: Vec<String> = (0..1_000)
        .map(|n| format!("how to grow broad beans {n}"))
        .collect();
    let mut still_running = Vec::new();

    for (index, batch) in terms.chunks(100).enumerate() {
        let started = match start_batch(&client, batch).await {
            Ok(search) => search,
            Err(error) if error.kind() == ErrorKind::RateLimit => {
                println!(
                    "Rate limited at batch {index}; start again from it after {} seconds",
                    error.retry_after().unwrap_or_default().as_secs()
                );
                break;
            }
            Err(error) => return Err(error),
        };
        match client.wait_for_search(&started.id).await {
            Ok(search) => {
                let status = search.status.as_ref().map_or("unknown", |s| s.as_str());
                println!("Batch {index}: {} {status}", search.id);
                if let Some(rate_limit) = search.meta.as_ref().and_then(|m| m.rate_limit.as_ref()) {
                    println!("  {} requests left", rate_limit.remaining);
                }
            }
            Err(error) if error.kind() == ErrorKind::SearchWaitTimeout => {
                still_running.push(started.id);
            }
            Err(error) => return Err(error),
        }
    }
    if !still_running.is_empty() {
        println!("Still running: {}", still_running.join(", "));
    }
    Ok(())
}
// snippet:end
