//! Start a search, then wait for it with a bound.
//!
//! Run it with `ALSOASKED_API_KEY` set to a sandbox key: `cargo run --example start_and_wait`.

// snippet:start start_and_wait op.startSearch helper.waitForSearch
use std::time::Duration;

use alsoasked::Client;

#[tokio::main]
async fn main() -> Result<(), alsoasked::Error> {
    let client = Client::from_env()?;
    let pending = client
        .start_search(["When to plant out broad beans?"])
        .await?;
    println!("Started {}", pending.id);

    let search = client
        .wait_for_search(&pending.id)
        .wait_timeout(Duration::from_secs(120))
        .await?;
    if let Some(status) = &search.status {
        println!("{}: {status}", search.id);
    }
    Ok(())
}
// snippet:end
