//! List one page of the search history, and read the rate limit from its response.
//!
//! Run it with `ALSOASKED_API_KEY` set to a sandbox key: `cargo run --example list_searches`.

// snippet:start list_searches op.listSearches helper.SearchSummary.isDeleted
use alsoasked::Client;

#[tokio::main]
async fn main() -> Result<(), alsoasked::Error> {
    let client = Client::from_env()?;
    let page = client.list_searches(Some(1), Some(4)).await?;

    for summary in &page.results {
        if summary.is_deleted() {
            println!("{}: deleted", summary.id);
        } else {
            let status = summary.status.as_ref().map_or("unknown", |s| s.as_str());
            println!("{}: {} {}", summary.id, status, summary.terms.join(" | "));
        }
    }
    println!("Page {} of {} searches", page.page, page.total);
    if let Some(rate_limit) = &page.meta.rate_limit {
        println!("Rate limit remaining: {}", rate_limit.remaining);
    }
    Ok(())
}
// snippet:end
