//! Perform a search with every search input set.
//!
//! Run it with `ALSOASKED_API_KEY` set to a sandbox key: `cargo run --example perform_search`.

// snippet:start perform_search op.performSearch
use alsoasked::{Client, Coordinates, Language, Region};

#[tokio::main]
async fn main() -> Result<(), alsoasked::Error> {
    let client = Client::from_env()?;
    let search = client
        .perform_search([
            "When to plant out broad beans?",
            "How to grow broad beans?",
            "When to harvest broad beans?",
        ])
        .language(Language::EN)
        .region(Region::GB)
        .depth(3)
        .fresh(false)
        .notify_webhooks(true)
        .coordinates(Coordinates::new(51.5072, -0.1276))
        .await?;

    for query in &search.queries {
        println!("{}: {}", query.term, query.status.as_str());
        if query.is_success() {
            for result in query.results_depth_first() {
                println!("  {}", result.question);
            }
        }
    }
    Ok(())
}
// snippet:end
