//! The README quick start: perform a search on the sandbox and print each term's questions.
//!
//! Run it with `ALSOASKED_API_KEY` set to a sandbox key: `cargo run --example quickstart`.

// snippet:start quickstart ctor.fromEnv op.performSearch helper.Query.isSuccess helper.Query.resultsDepthFirst
use alsoasked::Client;

#[tokio::main]
async fn main() -> Result<(), alsoasked::Error> {
    let client = Client::from_env()?;
    let search = client
        .perform_search(["how to brew coffee"])
        .language("en")
        .region("gb")
        .await?;

    for query in &search.queries {
        println!("{}", query.term);
        if !query.is_success() {
            println!("  status: {}", query.status);
        }
        for result in query.results_depth_first() {
            println!("  {}", result.question);
        }
    }
    println!("Credits left: {:?}", search.meta.and_then(|m| m.credits));
    Ok(())
}
// snippet:end
