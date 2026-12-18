//! Customize the HTTP client with your own `reqwest::ClientBuilder`, such as for TLS, proxy or
//! connection-pool settings. The SDK disables redirects, overrides the builder's read timeout and
//! applies its per-request timeouts.
//!
//! Run it with `ALSOASKED_API_KEY` set to a sandbox key: `cargo run --example custom_transport`.

// snippet:start custom_http_client option.httpClient
use alsoasked::{Client, reqwest};

#[tokio::main]
async fn main() -> Result<(), Box<dyn std::error::Error>> {
    let api_key = std::env::var("ALSOASKED_API_KEY")?;
    let mut builder = Client::builder(&api_key).http_client(reqwest::Client::builder());
    if let Ok(base_url) = std::env::var("ALSOASKED_BASE_URL")
        && !base_url.is_empty()
    {
        builder = builder.base_url(&base_url);
    }
    let client = builder.build()?;
    let account = client.get_account().await?;
    println!("Credits: {}", account.credits);
    Ok(())
}
// snippet:end
