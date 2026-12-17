# Changelog

All notable changes to this project that its users need to know about are documented in this file. The format is based
on [Keep a Changelog](https://keepachangelog.com/en/1.1.0/), and this project follows
[Semantic Versioning](https://semver.org/spec/v2.0.0.html).

## [Unreleased]

### Added

- Initial release.
- A `logger` client option for request diagnostics.
- Per-call `with_request_timeout`, `with_max_retries` and `with_max_retry_wait` overrides on `Client`.
- `Client::resend` rebuilds a `perform_search` request from a `SearchOutcomeUnknown` error's inputs and key.

### Changed

- The README's testing section recommends wiremock with `base_url` instead of a custom `Transport`.
- Webhook verification checks the timestamp window before the signature.
- JSON numbers and timestamps decode with the standard parsers, with unusable values counted as missing.
- Response gzip compression is decoded by the HTTP client.
- Base URLs are parsed with the standard URL parser.
- `Retry-After` and `Date` accept every HTTP-date form, and rate-limit headers no longer use fixed caps.
- Attempt timeouts and body inactivity limits use the HTTP client's native timeouts.
- A bound or deadline ends with `SearchWaitTimeoutError`, `SearchOutcomeUnknownError` or `ApiTimeoutError` by state; a 429 sleep cut by a deadline is `ApiTimeoutError`.
- DELETE treats a typed `not_found` on a retry after a lost response or 5xx as success without a confirming GET.
- Server-supplied response text and headers return as received instead of being redacted.
- `http_client` takes a `reqwest::Client`; the built-in client keeps redirects off and an injected client keeps its own redirect policy and timeouts.

### Removed

- API v1 webhook bodies are rejected as malformed; the webhook format is always `v1.1`.
- `Search::is_deleted()` and `SearchSummary::is_deleted()`; read the `deleted` field instead.
- The public `Transport` trait and `PartialFailure` type; inject a `reqwest::Client` with `http_client` instead.
