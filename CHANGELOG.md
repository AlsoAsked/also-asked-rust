# Changelog

All notable changes to this project that its users need to know about are documented in this file. The format is based
on [Keep a Changelog](https://keepachangelog.com/en/1.1.0/), and this project follows
[Semantic Versioning](https://semver.org/spec/v2.0.0.html).

## [Unreleased]

## [1.0.0] - 2026-12-17

The first release of the AlsoAsked Rust client, version 1.0.0.

### Added

- The AlsoAsked API client: perform, start and wait for searches, read the search history, delete searches, read the
  account and walk result trees with typed models.
- Async-first searches with `wait_timeout` and `deadline` bounds, automatic retries for no response, 5xx and 429
  responses, and idempotency keys for search creation.
- A 130-second default `request_timeout` covering each whole attempt, including connect, response headers and the
  body, plus a separate 30-second body inactivity limit after the response headers. The SDK sets reqwest's
  per-request timeout and overrides reqwest's read timeout.
- Per-call `with_request_timeout`, `with_max_retries` and `with_max_retry_wait` overrides on `Client`.
- `Client::resend` and `Client::resend_start` rebuild a `perform_search` or `start_search` request from a
  `SearchOutcomeUnknown` error's inputs and key.
- `http_client` accepts your own `reqwest::ClientBuilder`; the SDK disables redirects, overrides its read timeout and
  applies its own request and body inactivity timeouts. `reqwest` is re-exported as `alsoasked::reqwest`.
- The `client`, `rustls` and `webhooks` default features, plus `native-tls`: choose the built-in reqwest transport
  and its TLS backend. The `client` feature requires `rustls` or `native-tls`; to inject a `reqwest` client that has
  its own TLS feature, disable `client`. `webhooks` enables `verify_webhook` and `alsoasked::testing`.
- The `futures-03` feature for the `SearchPager` `Stream` implementation.
- The `tracing` feature, emitting debug events for request attempts, retries and responses.
- Webhook verification with `verify_webhook` and `alsoasked::testing`, which checks the timestamp window before the
  signature, rejects API v1 bodies without an `event_id` as malformed, and decodes the `v1.1` webhook format.
