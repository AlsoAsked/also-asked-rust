//! Wrap your own reqwest client as a `Transport`, with redirects off.
//!
//! Run it with `ALSOASKED_API_KEY` set to a sandbox key: `cargo run --example custom_transport`.

// snippet:start custom_http_client option.httpClient
use std::sync::Arc;
use std::sync::atomic::{AtomicUsize, Ordering};

mod support {
    use alsoasked::{PartialFailure, Transport};
    include!("support/my_http_client.rs");
}

use alsoasked::Client;
use support::MyHttpClient;

#[tokio::main]
async fn main() -> Result<(), Box<dyn std::error::Error>> {
    let api_key = std::env::var("ALSOASKED_API_KEY")?;
    let requests = Arc::new(AtomicUsize::new(0));
    let http = MyHttpClient::new(Arc::clone(&requests), false, None)?;
    let mut builder = Client::builder(&api_key).http_client(http);
    if let Ok(base_url) = std::env::var("ALSOASKED_BASE_URL")
        && !base_url.is_empty()
    {
        builder = builder.base_url(&base_url);
    }
    let client = builder.build()?;
    let account = client.get_account().await?;
    println!(
        "Credits: {} after {} request",
        account.credits,
        requests.load(Ordering::Relaxed)
    );
    Ok(())
}
// snippet:end
