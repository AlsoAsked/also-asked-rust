//! One arm per error kind, plus the default arm every match on an SDK enum needs.
//!
//! Run it with `ALSOASKED_API_KEY` set to a sandbox key: `cargo run --example handle_errors`.

// snippet:start handle_errors op.getAccount
use alsoasked::{Client, Error, ErrorKind};

fn advice(error: &Error) -> &'static str {
    match error.kind() {
        ErrorKind::Configuration => "fix the API key or the client options",
        ErrorKind::InvalidArgument => "fix the argument the error names; nothing was sent",
        ErrorKind::Authentication => "check the API key, and that API access is on for the account",
        ErrorKind::InsufficientPlan => "the plan has no API access",
        ErrorKind::InsufficientCredits => "buy credits, or wait for the plan's credits to reset",
        ErrorKind::BadRequest => "the request body wasn't valid JSON",
        ErrorKind::Validation => "fix the inputs the field errors name",
        ErrorKind::NotFound => "the search isn't in the search history",
        ErrorKind::UnknownEndpoint => "check that the base URL ends with /v1.1",
        ErrorKind::MethodNotAllowed => "check the base URL; the method isn't allowed there",
        ErrorKind::IdempotencyKeyMismatch => "use a new idempotency key for a different search",
        ErrorKind::RateLimit => "wait for retry_after, then try again",
        ErrorKind::Server => "try again; no search was charged",
        ErrorKind::Api => "try again later, and give support the request ID",
        ErrorKind::UnexpectedResponse => "give support the request ID",
        ErrorKind::ApiConnection => "check the network, then try again",
        ErrorKind::ApiTimeout => "try again, or raise request_timeout",
        ErrorKind::SearchOutcomeUnknown => {
            "resend with the same terms and the error's idempotency key"
        }
        ErrorKind::SearchWaitTimeout => "call wait_for_search with the error's search ID",
        ErrorKind::SearchDeleted => "the search was deleted",
        ErrorKind::WebhookVerification => "answer 401",
        ErrorKind::WebhookMalformedBody => "answer 2xx and log the event",
        ErrorKind::WebhookBodyTooLarge => "answer 413 and log the event",
        _ => "an error kind this version of the example doesn't know",
    }
}

#[tokio::main]
async fn main() {
    let result = match Client::from_env() {
        Ok(client) => client.perform_search([" "]).await,
        Err(error) => Err(error),
    };
    match result {
        Ok(search) => println!("Search {}: ok", search.id),
        Err(error) => {
            println!("{}", advice(&error));
            for field_error in error.field_errors() {
                let field = field_error.field.as_deref().unwrap_or("body");
                println!("{field}: {}", field_error.message);
            }
            println!(
                "requestId={} rayId={} retryable={}",
                error.request_id().unwrap_or("none"),
                error.ray_id().unwrap_or("none"),
                error.is_retryable()
            );
        }
    }
}
// snippet:end
