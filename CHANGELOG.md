# Changelog

All notable changes to this project that its users need to know about are documented in this file. The format is based
on [Keep a Changelog](https://keepachangelog.com/en/1.1.0/), and this project follows
[Semantic Versioning](https://semver.org/spec/v2.0.0.html).

## [Unreleased]

### Added

- Initial release.
- A `logger` client option for request diagnostics.
- Per-call `with_request_timeout`, `with_max_retries` and `with_max_retry_wait` overrides on `Client`.

### Changed

- The README's testing section recommends wiremock with `base_url` instead of a custom `Transport`.
