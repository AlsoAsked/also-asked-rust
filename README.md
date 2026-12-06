# AlsoAsked Rust client

Package `alsoasked`, import `alsoasked`

Pre-release; names may change before 1.0.0. This is a signature-only stub: nothing is published, and every call
panics with "not implemented".

The Rust client for the [AlsoAsked API](https://developers.alsoasked.com): perform searches, read the search history
and verify webhook events.

## Install

```sh
cargo add alsoasked tokio --features tokio/macros,tokio/rt-multi-thread
```

Needs Rust 1.88 or later and a Tokio 1.x runtime with the time driver.

## Quick start

Create a sandbox key at <https://alsoasked.com/developer/keys> (any plan) and set `ALSOASKED_API_KEY`.

<!-- snippet: quickstart -->
```rust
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
```

`perform_search` waits until the search is complete: typically 15 to 30 seconds, and up to 20 minutes. In a web
request, use `start_search` and a webhook instead.

## Configuration

- The key's prefix picks the API: `aa-live-` the live API, `aa-sandbox-` the sandbox. `Client::builder(key)` sets the
  options: `environment` (an assertion, checked against the key), `base_url`, `request_timeout`, `max_retries`,
  `max_retry_wait`, `http_client` and `user_agent_suffix`. Durations are `std::time::Duration`.
- `Client::from_env()` also reads `ALSOASKED_BASE_URL` when it is set, for example to reach a mock server.
- The client is cheap to clone and safe to share across tasks. The SDK is async only. A synchronous program calls it
  through `tokio::runtime::Builder::new_current_thread().enable_all().build()?.block_on(...)`.
- Search inputs are methods on the request `perform_search` and `start_search` return: `language`, `region`, `depth`,
  `fresh`, `notify_webhooks`, `coordinates`, `idempotency_key` and `deadline`. Language and region codes are
  case-sensitive and are the API's codes (`Language::IW`, not `he`, for Hebrew), so use the constants.
- Features: `rustls` (default) is the built-in transport, `webhooks` (default) adds `verify_webhook` and
  `alsoasked::testing`, and `futures-03` makes `SearchPager` a `futures_core::Stream`.

## Errors

Every error is an `alsoasked::Error`. Branch on `error.kind()`, always with a default arm, because later releases
can add kinds.

<!-- snippet: handle_errors -->
```rust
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
        Ok(client) => client.get_account().await,
        Err(error) => Err(error),
    };
    match result {
        Ok(account) => println!("{} credits", account.credits),
        Err(error) => {
            println!("{error}: {}", advice(&error));
            println!(
                "request ID {:?}, Ray ID {:?}, retryable {}",
                error.request_id(),
                error.ray_id(),
                error.is_retryable()
            );
        }
    }
}
```

`error.is_retryable()` says whether sending the exact call again is safe. It is false for
`ErrorKind::SearchOutcomeUnknown`: the search may have been created and charged, so resend with the same terms in the
same order, the same inputs and `.idempotency_key(key)` with `error.idempotency_key()`, before
`error.retry_before()`.

## Retrying yourself

Create the idempotency key outside your retry loop with `client.new_idempotency_key()`, and pass it with
`.idempotency_key(key)` on every attempt, with the same terms in the same order. A resend within 24 hours returns
the search the key created without charging again.

## Queue jobs

Store the idempotency key with the job when you enqueue it, and pass it on every run, so a redelivery or a cron
re-run gets the same search back.

## Webhooks

Verify each delivery inside the request handler with the raw body bytes, then queue the event's `search.id`. This
axum handler answers 401 to a request that fails verification, 2xx to an authentic body it can't use, 413 to a body
over the limit, and 2xx to an event from the other environment, which it ignores.

<!-- snippet: webhooks_axum -->
```rust
use alsoasked::{Client, Environment, ErrorKind, verify_webhook};
use axum::{
    Router,
    body::Bytes,
    extract::{DefaultBodyLimit, State},
    http::{HeaderMap, StatusCode},
    routing::post,
};
use tokio::sync::mpsc;

#[derive(Clone)]
struct App {
    environment: Environment,
    signing_key: String,
    queue: mpsc::UnboundedSender<String>,
}

async fn webhook(State(app): State<App>, headers: HeaderMap, body: Bytes) -> StatusCode {
    match verify_webhook(&body, &headers, &app.signing_key) {
        Ok(event) => {
            // One signing key signs live and sandbox: ignore the other environment's events.
            // A v1 body has no environment; accept it only for a search ID this app made.
            if event.environment.is_some_and(|env| env != app.environment) {
                return StatusCode::OK;
            }
            // Queue the search ID and answer at once; the job deduplicates on event.event_id.
            match app.queue.send(event.search.id) {
                Ok(()) => StatusCode::OK,
                Err(_) => StatusCode::SERVICE_UNAVAILABLE,
            }
        }
        Err(error) => match error.kind() {
            ErrorKind::WebhookVerification => StatusCode::UNAUTHORIZED,
            ErrorKind::WebhookMalformedBody => {
                eprintln!("ignoring a malformed webhook body: {error}");
                StatusCode::OK
            }
            ErrorKind::WebhookBodyTooLarge => {
                eprintln!("webhook body too large: {error}");
                StatusCode::PAYLOAD_TOO_LARGE
            }
            _ => StatusCode::INTERNAL_SERVER_ERROR,
        },
    }
}

#[tokio::main]
async fn main() -> Result<(), Box<dyn std::error::Error>> {
    let (queue, mut jobs) = mpsc::unbounded_channel();
    let app = App {
        environment: Client::from_env()?.environment(),
        signing_key: std::env::var("ALSOASKED_WEBHOOK_SIGNING_KEY")?,
        queue,
    };
    tokio::spawn(async move {
        while let Some(search_id) = jobs.recv().await {
            println!("search {search_id} changed");
        }
    });
    // axum's default body limit is 2 MB; a large depth-3 search is far bigger.
    let router = Router::new()
        .route("/webhooks/alsoasked", post(webhook))
        .layer(DefaultBodyLimit::max(1 << 30))
        .with_state(app);
    let listener = tokio::net::TcpListener::bind("127.0.0.1:3000").await?;
    axum::serve(listener, router).await?;
    Ok(())
}
```

| Framework | Handler | Body limit |
|---|---|---|
| axum | [examples/webhooks/axum](examples/webhooks/axum/main.rs) | `DefaultBodyLimit` is 2 MB; raised with `DefaultBodyLimit::max` |
| actix-web | not written yet | `PayloadConfig` is 256 KiB; raise it with `PayloadConfig::limit` |

- AlsoAsked waits 30 seconds for the whole delivery, so receive, verify and answer within that time. A handler that
  answers later may still have received the event, and it is sent again with the same `event_id`.
- Answer with an empty or tiny body; a response body over 1 MiB fails the attempt.
- HTTPS endpoints need a valid certificate from a public CA, with its full chain.
- Redirects aren't followed. There are up to 10 attempts over about 45 minutes. Every retry has a new timestamp and
  signature, the same `event_id`, and a body rebuilt from the current search. Deduplicate on `event.event_id` and
  branch on `event.search.status`.
- Test your handler with `alsoasked::testing::sign_webhook_for_testing`.

## Rate limits

The API allows 200 requests per rolling 5 minutes, per API key and per IP. The SDK sleeps out a 429's `Retry-After`
up to `max_retry_wait` (60 seconds by default), then returns `ErrorKind::RateLimit` with `retry_after()`. Pace a long
walk of the search history with `list_searches` and its `meta.rate_limit`.

## Large bodies

A 1,000-term search is about 67 MB at depth 2 and about 250 MB at depth 3. The client buffers each response and
webhook body in memory. For searches that large, set `notify_webhooks(false)` and poll.

## Blocking times

Worst case to the last response headers, under the defaults:

| Call | Worst case |
|---|---|
| `get_account`, `list_searches`, `get_search`, `delete_search` | about 2.5 minutes |
| `start_search` | about 2.8 minutes |
| `perform_search`, one term (the `POST`) | about 4.2 minutes |
| `perform_search` and `wait_for_search`, whole call | 20 minutes (`wait_timeout`) |

Reading a large body adds time that only the body inactivity limit bounds. To bound a whole call, set
`.deadline(instant)` on the request; serverless handlers should also set `max_retry_wait` to zero.

## Network

The built-in transport is reqwest with rustls. It uses the system proxy settings (`HTTPS_PROXY`, `NO_PROXY`), but not
SOCKS proxies. On Linux, TLS trusts the system CA bundle, so `FROM scratch` and other minimal images need the
`ca-certificates` package. For anything else, implement `Transport` over your own client; it must not follow
redirects.

## Verifying a release

Nothing is released yet. Releases will carry a GitHub artifact attestation of the `.crate`, checked with
`gh attestation verify` (gh 2.102.0 or later). Builds run on AlsoAsked's own runners, so
`--deny-self-hosted-runners` rejects them.

## Support policy

This SDK targets the AlsoAsked API v1.1. The MSRV rises only in a minor release, and never to a Rust release less than
six months old. Only the latest major version gets fixes. Report security problems as [SECURITY.md](SECURITY.md)
says.

## Links

- [API reference](https://developers.alsoasked.com) and its [llms.txt](https://developers.alsoasked.com/llms.txt)
- [Examples](examples/)
- [Changelog](CHANGELOG.md)
