//! A wait bound raises `SearchWaitTimeoutError`; keep waiting with the same search ID.
//!
//! Run it with `ALSOASKED_API_KEY` set to a sandbox key: `cargo run --example wait_timeout`.

// snippet:start wait_timeout helper.waitForSearch
use std::time::Duration;

use alsoasked::{Client, ErrorKind};

#[tokio::main]
async fn main() -> Result<(), alsoasked::Error> {
    let client = Client::from_env()?;
    let started = client
        .start_search(["When to plant out broad beans?"])
        .await?;

    let search = match client
        .wait_for_search(&started.id)
        .wait_timeout(Duration::from_secs(0))
        .await
    {
        Ok(search) => search,
        Err(error) if error.kind() == ErrorKind::SearchWaitTimeout => {
            let search_id = error.search_id().map(str::to_owned).ok_or(error)?;
            println!("Still running: {search_id}");
            client.wait_for_search(&search_id).await?
        }
        Err(error) => return Err(error),
    };
    let status = search.status.as_ref().map_or("unknown", |s| s.as_str());
    println!("Search {}: {}", search.id, status);
    Ok(())
}
// snippet:end
