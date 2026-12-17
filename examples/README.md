# Examples

Each core example is one file in this directory and runs against the API (or the local mock server):

| Example | Shows |
|---|---|
| `quickstart.rs` | The README quick start with `from_env()`. |
| `get_account.rs` | Credits, plan credits, pay-as-you-go credits and `meta.rate_limit`. |
| `perform_search.rs` | One search with every search input set. |
| `search_options.rs` | Language, region and depth options. |
| `start_and_wait.rs` | `start_search()` then `wait_for_search()` with a wait timeout. |
| `get_search.rs` | `get_search()` then `results_depth_first()`. |
| `delete_search.rs` | Deleting a search. |
| `list_searches.rs` | One page of history and its rate limit. |
| `iterate_searches.rs` | Walking the history and resuming from a rate limit. |
| `idempotency_key.rs` | Creating a key once and storing it with the work. |
| `custom_transport.rs` | Supplying a configured `reqwest::ClientBuilder`; the SDK disables redirects. |
| `configuration.rs` | `Client::builder()` options. |
| `handle_errors.rs` | An arm for every error kind, with request IDs. |
| `catch_errors.rs` | The handful of error kinds most callers handle. |
| `safe_resend.rs` | Resending after `SearchOutcomeUnknown` with `Client::resend` or `Client::resend_start`. |
| `retry_loop.rs` | A caller-owned retry loop with one key. |
| `rate_limits.rs` | Waiting out a short 429 and reading the rate limit. |
| `timeouts_and_cancellation.rs` | `request_timeout`, a deadline, and the key after a timeout. |
| `wait_timeout.rs` | Handling `SearchWaitTimeout` with the same search ID. |
| `bulk_search.rs` | About 1,000 terms in batches. |
| `queue_job.rs` | A queue job that stores its key in a tokio task. |
| `serverless.rs` | `start_search()` with a short deadline and a stored key. |
| `verify_webhook.rs` | Checking raw webhook bytes and headers. |
| `sign_webhook.rs` | Signing the sample body for a handler test. |
| `testing.rs` | Testing with an injected `reqwest::ClientBuilder` and signed webhooks. |

Run a core example with `ALSOASKED_API_KEY` set to a sandbox key:

```sh
cargo run --example quickstart
```

The expected output of every example against the mock server is in `expected/`. The framework webhook
handlers live in the unpublished `examples/` crate with its own lockfile: `webhooks/axum/main.rs` (the README handler)
and `webhooks/actix/main.rs`. Build and test that crate with:

```sh
cargo build --manifest-path examples/Cargo.toml --bins
cargo test --manifest-path examples/Cargo.toml --bins
```

Run the core examples and the README axum handler against the mock server with `mise run examples`. The actix-web
handler is advisory: its mock-delivery check runs with `python3 tools/run_handlers.py actix`.
