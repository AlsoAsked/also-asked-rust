//! Customize the HTTP client with your own reqwest client, with redirects off.
//!
//! Run it with `ALSOASKED_API_KEY` set to a sandbox key: `cargo run --example custom_transport`.

// snippet:start custom_http_client option.httpClient
use alsoasked::Client;

#[tokio::main]
async fn main() -> Result<(), Box<dyn std::error::Error>> {
    let api_key = std::env::var("ALSOASKED_API_KEY")?;
    let http = reqwest::Client::builder()
        .redirect(reqwest::redirect::Policy::none())
        .build()?;
    let mut builder = Client::builder(&api_key).http_client(http);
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
