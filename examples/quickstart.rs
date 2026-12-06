//! The README quick start: perform a search on the sandbox and print each term's questions.
//!
//! Run it with `ALSOASKED_API_KEY` set to a sandbox key: `cargo run --example quickstart`.

// snippet:start quickstart op.performSearch helper.Query.isSuccess helper.Query.resultsDepthFirst
use alsoasked::Client;

#[tokio::main]
async fn main() -> Result<(), alsoasked::Error> {
    let client = Client::from_env()?;
    let search = client.perform_search(["how to brew coffee"]).await?;
    for query in &search.queries {
        if query.is_success() {
            println!("{}", query.term);
            for result in query.results_depth_first() {
                println!("  {}", result.question);
            }
        } else {
            println!("{}: {}", query.term, query.status);
        }
    }
    println!("credits: {:?}", search.meta.and_then(|meta| meta.credits));
    Ok(())
}
// snippet:end
