//! Let the client wait out a short 429, then read the budget from the response headers.
//!
//! Run it with `ALSOASKED_API_KEY` set to a sandbox key: `cargo run --example rate_limits`.

// snippet:start rate_limits op.getAccount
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
    // max_retry_wait is the longest Retry-After the client sleeps for; 0 turns the wait off.
    let client = builder.max_retry_wait(Duration::from_secs(60)).build()?;

    match client.get_account().await {
        Ok(account) => {
            if let Some(rate_limit) = &account.meta.rate_limit {
                println!(
                    "{} of {} requests left",
                    rate_limit.remaining, rate_limit.limit
                );
            }
            println!("Credits: {}", account.credits);
        }
        Err(error) if error.kind() == ErrorKind::RateLimit => {
            println!(
                "Rate limited; retry after {} seconds",
                error.retry_after().unwrap_or_default().as_secs()
            );
            return Err(error.into());
        }
        Err(error) => return Err(error.into()),
    }
    Ok(())
}
// snippet:end
