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
