# Changelog

All notable changes to this project that its users need to know about are documented in this file. The format is based
on [Keep a Changelog](https://keepachangelog.com/en/1.1.0/), and this project follows
[Semantic Versioning](https://semver.org/spec/v2.0.0.html).

## [Unreleased]

The first release of the AlsoAsked Rust client, version 1.0.0.

### Added

- The AlsoAsked API client: perform, start and wait for searches, read the search history, delete searches, read the
  account, verify webhook events and sign webhook test deliveries.
- Per-call `with_request_timeout`, `with_max_retries` and `with_max_retry_wait` overrides on `Client`.
- `Client::resend` and `Client::resend_start` rebuild a `perform_search` or `start_search` request from a
  `SearchOutcomeUnknown` error's inputs and key.
- The `tracing` feature, emitting debug events for request attempts, retries and responses.
- The `client`, `rustls` and `native-tls` features: choose the built-in reqwest transport and its TLS backend.
- The `futures-03` feature for the `SearchPager` `Stream` implementation.

### Changed

- **Breaking:** `http_client` takes a `reqwest::ClientBuilder`; the SDK disables redirects and applies its
  per-request timeouts. `reqwest` is re-exported as `alsoasked::reqwest`.
- **Breaking:** the `logger` client option is removed; enable the `tracing` feature instead.
- **Breaking:** `request_timeout` defaults to 130 seconds for every operation and bounds the whole attempt,
  including the body; the 30-second body inactivity limit applies only after the response headers.
- **Breaking:** `hex` is enabled only by the `webhooks` feature.
- Webhook verification checks the timestamp window before the signature.
- JSON numbers and timestamps decode with the standard parsers, and the HTTP stack handles compression.
- Base URLs are parsed with the standard URL parser.
- `Retry-After` and `Date` accept every HTTP-date form; an overflowing or malformed `Retry-After` is unparsable.
- A bound or deadline ends with `SearchWaitTimeout`, `SearchOutcomeUnknown` or `ApiTimeout` by state; a 429 sleep cut
  by a deadline is `ApiTimeout`.
- DELETE treats a typed `not_found` on a retry after a lost response or 5xx as success without a confirming GET.
- **Breaking:** API v1 webhook bodies are rejected as malformed; the webhook format is always `v1.1`.
- Server-supplied response text and headers return as received instead of being redacted.
- Webhook out-of-window messages and enum documentation use neutral wording.
- The default webhook body cap is 32 MiB.

### Removed

- **Breaking:** `Search::is_deleted()` and `SearchSummary::is_deleted()`; read the `deleted` field instead.
- **Breaking:** the public `Transport` trait and `PartialFailure` type; inject a `reqwest::ClientBuilder` with
  `http_client` instead.
