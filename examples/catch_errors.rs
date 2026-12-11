//! The few error kinds most code handles differently, ending with the wildcard arm.
//!
//! Run it with `ALSOASKED_API_KEY` set to a sandbox key: `cargo run --example catch_errors`.

// snippet:start catch_errors op.performSearch
use alsoasked::{Client, ErrorKind};

#[tokio::main]
async fn main() -> Result<(), alsoasked::Error> {
    let client = Client::from_env()?;

    match client.perform_search(["how to make cold brew"]).await {
        Ok(search) => println!("Search {} is complete", search.id),
        Err(error) => match error.kind() {
            ErrorKind::InsufficientCredits => println!("Out of credits"),
            ErrorKind::RateLimit => {
                let wait = error.retry_after().unwrap_or_default();
                println!("Rate limited; retry after {} seconds", wait.as_secs());
            }
            ErrorKind::Validation => {
                for field_error in error.field_errors() {
                    let field = field_error.field.as_deref().unwrap_or("body");
                    println!("{field}: {}", field_error.message);
                }
            }
            _ => println!(
                "{error} (request ID {})",
                error.request_id().unwrap_or("none")
            ),
        },
    }
    Ok(())
}
// snippet:end
