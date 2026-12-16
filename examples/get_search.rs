//! Get one search and print every question depth first.
//!
//! Run it with `ALSOASKED_API_KEY` set to a sandbox key: `cargo run --example get_search`.

// snippet:start get_search op.getSearch helper.Search.isComplete helper.Search.isDeleted helper.Search.resultsDepthFirst helper.Result.resultsDepthFirst
use alsoasked::Client;

#[tokio::main]
async fn main() -> Result<(), alsoasked::Error> {
    let client = Client::from_env()?;
    let search = client
        .get_search("9J1VrsN0ku2E6xW8M5Xh3zylpfZgIcba")
        .await?;

    if search.is_deleted() {
        println!("Search {} was deleted", search.id);
        return Ok(());
    }
    if !search.is_complete() {
        println!("Search {} is still running", search.id);
        return Ok(());
    }
    for result in search.results_depth_first() {
        println!("{}", result.question);
    }
    Ok(())
}
// snippet:end
