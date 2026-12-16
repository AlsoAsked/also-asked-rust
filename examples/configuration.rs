//! The client options: a builder that insists on the sandbox and turns retries off.
//!
//! Run it with `ALSOASKED_API_KEY` set to a sandbox key: `cargo run --example configuration`.

// snippet:start configuration ctor.builder op.getAccount
use alsoasked::{Client, Environment};

#[tokio::main]
async fn main() -> Result<(), Box<dyn std::error::Error>> {
    let api_key = std::env::var("ALSOASKED_API_KEY")?;
    let mut builder = Client::builder(&api_key).environment(Environment::SANDBOX);
    if let Ok(base_url) = std::env::var("ALSOASKED_BASE_URL")
        && !base_url.is_empty()
    {
        builder = builder.base_url(&base_url);
    }
    let client = builder
        // Production: leave max_retries at its default. 0 turns the client's retries off, so CI
        // sees errors at once.
        .max_retries(0)
        .build()?;
    println!("Credits: {}", client.get_account().await?.credits);
    Ok(())
}
// snippet:end
