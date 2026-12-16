//! Delete a search from the search history.
//!
//! Run it with `ALSOASKED_API_KEY` set to a sandbox key: `cargo run --example delete_search`.

// snippet:start delete_search op.deleteSearch
use alsoasked::Client;

#[tokio::main]
async fn main() -> Result<(), alsoasked::Error> {
    let client = Client::from_env()?;
    let meta = client
        .delete_search("9J1VrsN0ku2E6xW8M5Xh3zylpfZgIcba")
        .await?;
    println!(
        "Deleted; request ID {}",
        meta.request_id.as_deref().unwrap_or("none")
    );
    Ok(())
}
// snippet:end
