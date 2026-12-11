//! Create the idempotency key once, keep it with the job, and pass it each time the job runs.
//!
//! Run it with `ALSOASKED_API_KEY` set to a sandbox key: `cargo run --example idempotency_key`.

// snippet:start idempotency_key helper.newIdempotencyKey op.performSearch
use alsoasked::Client;

#[tokio::main]
async fn main() -> Result<(), alsoasked::Error> {
    let client = Client::from_env()?;
    let terms = ["When to plant out broad beans?"];

    // Once, when you create the job. Store it with the job.
    let key = client.new_idempotency_key();

    // Each time the job runs. A repeat returns the search the key created and doesn't charge again.
    let search = client
        .perform_search(terms)
        .idempotency_key(key.clone())
        .await?;
    if let Some(status) = &search.status {
        println!("Search {}: {status}", search.id);
    }
    Ok(())
}
// snippet:end
