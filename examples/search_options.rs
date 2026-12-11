//! The README's search options: a search with a language, a region and a depth.
//!
//! Run it with `ALSOASKED_API_KEY` set to a sandbox key: `cargo run --example search_options`.

// snippet:start search_options op.performSearch
use alsoasked::{Client, Language, Region};

#[tokio::main]
async fn main() -> Result<(), alsoasked::Error> {
    let client = Client::from_env()?;
    let search = client
        .perform_search(["When to plant out broad beans?", "How to grow broad beans?"])
        .language(Language::EN)
        .region(Region::GB)
        .depth(3)
        .await?;
    if let Some(status) = &search.status {
        println!("Search {}: {status}", search.id);
    }
    Ok(())
}
// snippet:end
