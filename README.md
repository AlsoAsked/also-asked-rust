# AlsoAsked Rust SDK

The official Rust client for the [AlsoAsked API](https://developers.alsoasked.com). Give it a list of terms and get
back the People Also Ask questions for each one, as a tree of typed structs.

## Install

```sh
cargo add alsoasked tokio --features tokio/macros,tokio/rt-multi-thread
```

Requires Rust 1.88 or later. The SDK is async and every call needs a Tokio runtime with the time driver, which
`#[tokio::main]` starts, so the command adds `tokio` too.

The default features are `client` (the built-in reqwest transport), `rustls` (TLS through rustls and aws-lc-rs) and
`webhooks` (`verify_webhook` and `alsoasked::testing`). To use the system's native TLS without building aws-lc-sys,
install with `--no-default-features --features client,native-tls,webhooks`. Enable `tracing` for debug events and
`futures-03` for the `SearchPager` `Stream` implementation. Without `client`, `build()` needs a
`reqwest::ClientBuilder` passed to `http_client`; `reqwest` is re-exported as `alsoasked::reqwest`. The `client`
feature needs a TLS backend at compile time: enable `rustls` or `native-tls` with it, or disable `client` and inject
a client built by a reqwest that has a TLS feature (enable `rustls` or `native-tls`, or depend on reqwest with one of
its TLS features).

## Quick start

Create an API key at <https://alsoasked.com/developer/keys> and set it as `ALSOASKED_API_KEY`. Start with a sandbox
key (`aa-sandbox-...`): any account can create one, and the sandbox API returns test results and uses separate sandbox
credits. A live key (`aa-live-...`) calls the live API, which needs a Pro plan.

<!-- snippet: quickstart -->
```rust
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
```

Three things to know before you build on this:

- **`perform_search()` waits for the results**, typically 15 to 30 seconds. In a web request, use `start_search()` and
  a [webhook](#webhooks) instead.
- **Every term has its own status.** A search with the status `success` can still hold a term with `no_results` or
  `error`, so check `query.is_success()`.
- **Results are a tree.** Each question has the questions that appeared under it:

```text
Search          id, status, depth, language, region, created_at
├─ meta         request_id, credits, rate_limit
└─ queries[]    one Query per term: term, status
   └─ results[]     SearchResult: question, answer_excerpt, answer_href, answer_page_title, ai_overview, position
      └─ results[]  the child questions, down to the search's depth
```

`results_depth_first()` on a search, query or result walks the whole tree in one loop.

## What the client does

| Call | What it does |
|---|---|
| `perform_search(terms)` | Perform a search and wait until it is complete. Costs credits. |
| `start_search(terms)` | Start a search and return at once. Costs credits. |
| `wait_for_search(search_id)` | Wait for a search you started, polling until it is complete. |
| `get_search(search_id)` | Get a search and its results, in whatever state it is. |
| `list_searches(page, count)` | Get one page of the search history, newest first. |
| `iterate_searches(page, count)` | Loop over the whole search history, with `try_next()`. |
| `delete_search(search_id)` | Delete a search from the search history. |
| `get_account()` | Get the account, its plan and the credits left. |
| `verify_webhook(raw_body, headers, signing_key)` | Check a webhook request is from AlsoAsked and read its event. |

Every method and field has a doc comment.

## Search options

<!-- snippet: search_options -->
```rust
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
```

Each option is a method on the request that `perform_search()` and `start_search()` return: set them, then `.await`
it.

| Option | API default | What it does |
|---|---|---|
| `language`, `region` | `en`, `us` | Use the `Language` and `Region` constants: the codes are the API's own and case-sensitive. |
| `depth` | 2 | Levels of child questions, 1 to 3. |
| `fresh` | `false` | Fetch new results even when the API has stored results for a term. |
| `coordinates` | none | A `Coordinates::new(latitude, longitude)` to search from. |
| `notify_webhooks` | `true` | Send webhook events for this search. |
| `idempotency_key` | generated | See [Retrying without paying twice](#retrying-without-paying-twice). |

A term costs one credit at depth 1 or 2 and four at depth 3. Terms the API already has stored results for are free,
unless you set `.fresh(true)`.

## Start now, collect later

`start_search()` returns as soon as the search exists. Collect the results from a webhook, or wait for them yourself:

<!-- snippet: start_and_wait -->
```rust
use std::time::Duration;

use alsoasked::Client;

#[tokio::main]
async fn main() -> Result<(), alsoasked::Error> {
    let client = Client::from_env()?;
    let pending = client
        .start_search(["When to plant out broad beans?"])
        .await?;
    println!("Started {}", pending.id);

    let search = client
        .wait_for_search(&pending.id)
        .wait_timeout(Duration::from_secs(120))
        .await?;
    if let Some(status) = &search.status {
        println!("{}: {status}", search.id);
    }
    Ok(())
}
```

## Webhooks

`verify_webhook()` verifies the signature and the timestamp, then returns the event with its search. In axum:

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
    environment: Option<Environment>,
    signing_key: String,
    queue: mpsc::UnboundedSender<String>,
}

fn verify_and_queue(app: &App, headers: &HeaderMap, body: &[u8]) -> StatusCode {
    match verify_webhook(body, headers, &app.signing_key) {
        Ok(event) => {
            // One signing key signs live and sandbox: ignore the other environment's events.
            if let Some(event_environment) = event.environment
                && app
                    .environment
                    .as_ref()
                    .is_some_and(|ours| event_environment != *ours)
            {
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
            _ => StatusCode::INTERNAL_SERVER_ERROR,
        },
    }
}

async fn webhook(State(app): State<App>, headers: HeaderMap, body: Bytes) -> StatusCode {
    verify_and_queue(&app, &headers, &body)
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
            println!("Queued search {search_id}");
        }
    });
    // A large depth-3 search can be hundreds of MB (about 250 MB for 1,000 terms); axum's default limit is 2 MB.
    let router = Router::new()
        .route("/webhooks/alsoasked", post(webhook))
        .layer(DefaultBodyLimit::max(1 << 30))
        .with_state(app);
    let port = std::env::var("PORT")
        .ok()
        .and_then(|value| value.parse::<u16>().ok())
        .unwrap_or(3000);
    let listener = tokio::net::TcpListener::bind(("127.0.0.1", port)).await?;
    axum::serve(listener, router).await?;
    Ok(())
}
```

- Pass the raw body to `verify_webhook()` inside the request handler, answer with a 2xx within 30 seconds, and do the
  work in a queued job.
- One signing key signs live and sandbox events, so the handler ignores the events of the other environment.
- A delivery can arrive more than once: deduplicate on `event.event_id`.
- A delivery can be hundreds of megabytes: a 1,000-term depth-3 search is about 250 MB. axum's default body limit is
  2 MB, so the example raises it to 1 GiB with `DefaultBodyLimit`; pass `notify_webhooks(false)` and collect large
  searches with `get_search` instead if you do not need the full event.

The handler is in the examples as
[`webhooks/axum`](https://github.com/AlsoAsked/also-asked-rust/tree/main/examples/webhooks/axum).

## Errors

Every error the SDK returns is an `alsoasked::Error`. Match on `error.kind()` for the cases you handle differently,
then end with a wildcard arm, because later releases can add kinds:

<!-- snippet: catch_errors -->
```rust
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
```

| Kind | When |
|---|---|
| `Authentication`, `InsufficientPlan`, `InsufficientCredits`, `Validation`, `NotFound`, `RateLimit`, `Server`, `Api` | The API answered with an error; `error.status_code()` has the HTTP status. `Api` is a response with no kind of its own. |
| `ApiConnection`, `ApiTimeout` | No response arrived. |
| `SearchOutcomeUnknown` | A search was sent but no answer came back, so it may exist. See [Retrying without paying twice](#retrying-without-paying-twice). |
| `SearchWaitTimeout` | The search is still running. Carry on with `wait_for_search()` and `error.search_id()`. |
| `Configuration`, `InvalidArgument` | The key, an option or an argument is wrong; nothing was sent. |

[`examples/handle_errors.rs`](https://github.com/AlsoAsked/also-asked-rust/blob/main/examples/handle_errors.rs) has an
arm for every kind.

The SDK retries connection failures, 5xx responses and short rate-limit waits twice by default. Every error has
`is_retryable()` and `request_id()`.

## Retrying without paying twice

A search costs credits, so never send one twice by accident. Create an idempotency key, keep it with the work (the
queue job, the database row), and pass it every time that work runs:

<!-- snippet: idempotency_key -->
```rust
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
```

A key works for 24 hours, and the terms (in the same order) and the options must be the same each time. Store
`key.as_str()` with the work and read it back with `.parse::<IdempotencyKey>()`. If a call fails with
`SearchOutcomeUnknown`, the error carries the same key and the inputs: call `client.resend(inputs, key)` after
`perform_search()`, or `client.resend_start(inputs, key)` after `start_search()`, with `error.search_inputs()` and
`error.idempotency_key()` before `error.retry_before()`.
[`examples/safe_resend.rs`](https://github.com/AlsoAsked/also-asked-rust/blob/main/examples/safe_resend.rs) shows the
whole flow.

## Configuration

`Client::builder(api_key)` takes these as methods, then `build()` creates the client. `Client::from_env()` and
`Client::new(api_key)` use the defaults. Durations are `std::time::Duration`.

| Option | Default | What it does |
|---|---|---|
| `environment` | from the key | Insist on `Environment::SANDBOX` or `Environment::LIVE`; a key for the other one is a `Configuration` error. Use it in tests. |
| `request_timeout` | 130 seconds | How long each attempt may take, including connect, response headers and the body. The SDK sets reqwest's per-request timeout and overrides reqwest's read timeout. |
| `max_retries` | 2 | Automatic retries. 0 turns them off. |
| `max_retry_wait` | 60 seconds | The longest 429 `Retry-After` the SDK sleeps through before a non-poll retry; polls use `wait_timeout`. |
| `http_client` | built-in reqwest client | Your own `reqwest::ClientBuilder`. The SDK disables redirects, overrides its read timeout and applies its own per-request timeout plus post-headers body inactivity limit; configure TLS, proxy or connection pooling in it. |
| `base_url` | from the key | Another server, such as a mock. `from_env()` also reads `ALSOASKED_BASE_URL`. |
| `user_agent_suffix` | none | Text added to the `User-Agent` header. |

`with_request_timeout()`, `with_max_retries()` and `with_max_retry_wait()` return a new `Client` that uses those
values for its calls, leaving the original unchanged.

The SDK maps `request_timeout` to reqwest's per-request timeout, covering connect, response headers and body, and
overrides reqwest's read timeout so it can't cut off a header wait. After the response headers arrive, a 30-second
body inactivity limit bounds each gap between body bytes, so a header wait longer than 30 seconds doesn't time out.
An injected `reqwest::ClientBuilder` has redirects disabled, its read timeout overridden, and receives the same
per-request timeout and post-headers body inactivity limit.

Enable the `tracing` feature to emit debug events for request attempts, retries and responses on the `alsoasked`
target. Events carry the method, path, attempt, timeout and status, never the API key, a webhook signing key,
request or response bodies or header maps. A panicking subscriber is caught and ignored.

`perform_search()`, `start_search()` and `wait_for_search()` take `.deadline()`, and `perform_search()` and
`wait_for_search()` take `.wait_timeout()`.

## Testing

Use a sandbox key and `.environment(Environment::SANDBOX)`, so a test can never spend live credits.

To test without the network, serve canned responses from a local HTTP server and point the client at it with
`base_url`; [wiremock](https://crates.io/crates/wiremock) is the usual choice. A custom `reqwest::ClientBuilder` is
for changing the HTTP stack (TLS, proxy, connection pool), not for mocking; the SDK disables redirects.

To test your webhook handler, `testing::sign_webhook_for_testing()` signs a sample body the way AlsoAsked does:

<!-- snippet: sign_webhook -->
```rust
use alsoasked::{
    testing::{SAMPLE_WEBHOOK_BODY, sign_webhook_for_testing},
    verify_webhook,
};
use jiff::Timestamp;

fn main() -> Result<(), alsoasked::Error> {
    let body = SAMPLE_WEBHOOK_BODY.as_bytes();
    let headers = sign_webhook_for_testing(body, "a-test-signing-key", Timestamp::now());

    let event = verify_webhook(body, &headers, "a-test-signing-key")?;
    println!("Event {} for search {}", event.event_id, event.search.id);
    Ok(())
}
```

The timestamp is a `jiff::Timestamp`, so the test needs the `jiff` crate too.

## More

- [API documentation](https://developers.alsoasked.com): the endpoints, webhooks, rate limits and credits in full
- [Examples](https://github.com/AlsoAsked/also-asked-rust/tree/main/examples): the README's examples, an arm for every
  error kind and the axum and actix-web webhook handlers
- [CHANGELOG.md](CHANGELOG.md)
- Bugs and feature requests: [open an issue](https://github.com/AlsoAsked/also-asked-rust/issues). Help with your
  account: [alsoasked.com/contact](https://alsoasked.com/contact)
- [SECURITY.md](SECURITY.md): reporting a security problem, the supported versions and verifying a release

This crate follows semantic versioning and targets API v1.1. Only the latest major version gets fixes. MIT licence.
