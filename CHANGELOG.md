# Changelog

All notable changes to this project that its users need to know about are documented in this file. The format is based
on [Keep a Changelog](https://keepachangelog.com/en/1.1.0/), and this project follows
[Semantic Versioning](https://semver.org/spec/v2.0.0.html).

## [Unreleased]

## [1.0.1] - 2026-12-18

### Fixed

- The custom transport and testing examples build in a project that depends only on `alsoasked` and `tokio`.
- The search history example waits for the rate limit to reset before it resumes.
- The webhook verification example says to set `ALSOASKED_WEBHOOK_SIGNING_KEY` when it's missing.

## [1.0.0] - 2026-12-17

### Added

- Initial release.
