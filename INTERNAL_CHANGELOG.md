# Internal changelog

The development history of this SDK: refactors, tests, tooling, CI and the other changes its users don't see. It
is written by hand, in the same commit as the change, in the format of [Keep a Changelog](https://keepachangelog.com/en/1.1.0/).
Anything a user of the SDK needs to know about goes in [CHANGELOG.md](CHANGELOG.md) instead.

## [Unreleased]

### Added

- A signature-only stub of the v1 surface: `Client`, `ClientBuilder`, the builders for `perform_search`,
  `start_search` and `wait_for_search`, awaited through `IntoFuture`, `SearchPager`, the models, `Error` with `ErrorKind`, the `Transport` trait, `verify_webhook` and
  `alsoasked::testing`. Every body panics with "not implemented". The `.crate` holds only `src/`, the README,
  the changelog and the licence.
- `Language` and `Region` constants generated from the conformance repo's `locales.json`, as open-enum newtypes
  with associated constants such as `Language::ZH_CN`.
- The conformance repo as a submodule at `conformance/`, the names check against its names table, and the README
  draft with the quick start, errors and axum webhook examples.
- CI on push: lint, tests, every feature combination, the MSRV build, the names check, the examples, the publish
  dry run, the package hash on two runners (m7a and m7i) and the advisory clippy nursery run.

### Changed

- The development history moved from `CHANGELOG.md` to this file. `CHANGELOG.md` now lists only the changes users of the SDK need to know about, starting with "Initial release".
- The conformance submodule moves to 234d219, the commit the contract-v1.0.0 tag will name.
- The conformance submodule moves to b29858b, whose names table lists the stub's names, so the names check
  reports no problems. `biome.json` is in Biome's multi-line format and the lint checks it again.
- The conformance submodule moves to fc35551, where the owner has accepted the proposed names and Rust's
  enum-constant form (`Language::ZH_CN`, `#[non_exhaustive]` `WebhookFormat`) is stated in the case rules.
- The conformance submodule moves to contract-v1.1.15 and `mise run sync-shared` refreshes the shared files.
- `serde` is locked at 1.0.228 in both lockfiles, as 1.0.229 was yanked and the advisories check rejects it.

### Fixed

- `SECURITY.md` writes the email address in angle brackets, as the Markdown lint asks.
