//! Walk the whole history, and resume from the error's page after a rate limit.
//!
//! Run it with `ALSOASKED_API_KEY` set to a sandbox key: `cargo run --example iterate_searches`.

// snippet:start iterate_searches helper.iterateSearches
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
    // Production: leave max_retry_wait at its default; zero raises at the first rate limit to
    // show how iteration resumes from error.page().
    let client = builder.max_retry_wait(Duration::ZERO).build()?;

    let mut pager = client.iterate_searches(Some(1), Some(2));
    loop {
        match pager.try_next().await {
            Ok(Some(summary)) => {
                if summary.deleted {
                    println!("{}: deleted", summary.id);
                } else {
                    let status = summary.status.as_ref().map_or("unknown", |s| s.as_str());
                    println!("{}: {}", summary.id, status);
                }
            }
            Ok(None) => break,
            Err(error) if error.kind() == ErrorKind::RateLimit => {
                // Wait out the limit before resuming, or the next page is rate limited too.
                let wait = error.retry_after().unwrap_or(Duration::from_secs(60));
                println!("Rate limited; retry after {} seconds", wait.as_secs());
                tokio::time::sleep(wait).await;
                let page = error.page().unwrap_or(1);
                pager = client.iterate_searches(Some(page), Some(2));
            }
            Err(error) => return Err(error.into()),
        }
    }
    Ok(())
}
// snippet:end
