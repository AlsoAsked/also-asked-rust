# Internal changelog

The development history of this SDK: refactors, tests, tooling, CI and the other changes its users don't see. It
is written by hand, in the same commit as the change, in the format of [Keep a Changelog](https://keepachangelog.com/en/1.1.0/).
Anything a user of the SDK needs to know about goes in [CHANGELOG.md](CHANGELOG.md) instead.

## [Unreleased]

### Added

- Incoming JSON parsing keeps each number token exactly (`JsonValue`, with serde_json's `raw_value` feature only, never `arbitrary_precision`), so depending on the SDK no longer changes an app's own serde behaviour. `Search`, `SearchSummary` and `WebhookEvent` serialise in the wire shape their `Deserialize` implementations read, with coordinates flattened and the null-queries flag preserved.
- Consolidate the request pipeline: `SearchInputs` lives in `request.rs`; `Error` stores one field struct instead of copying 28 fields; `Request` has an `http::Method` and one constructor per operation; retryable statuses have one home in `retry.rs`; the decode failure handling is one helper; `ConfigOptions` and `Classify` carry their arguments; and the conformance submodule moves to `contract-v1.12.2` with the corrected resend form and timestamp bound.
- `tools/check-coverage.py`'s transport exclusions follow the feature-gated line numbers.
- CI has the full push gates: lint (including yamllint, nightly names, docs, deny), default and all-feature tests, the conformance results check with the mock server, the coverage floors, feature powerset, MSRV tests, the lowest-dependency leg, the advisory nursery run, cargo-semver-checks report-only, the examples and handlers, package dry-run and hash, the packaging test, and the sandbox smoke job. `windows.yml` runs the default tests and wire cases on the RunsOn Windows image, and `release.yml` implements the crates.io build/verify/attest/publish/finish flow with the `CRATES_SKIP_PUBLISH` first-upload switch and the dispatch-only OIDC exchange check. `tests/sandbox_smoke.rs`, the health tasks and `mise.lock`'s coverage and semver tools complete the weekly and local checks. The conformance submodule moves to `contract-v1.12.1`, which names Rust's conformance jobs for `release.py`; the Rust job's tag-ruleset check name is `conformance results`.
- The examples are the full contract set as `examples/*.rs` in the crate, with expected outputs for the mock sessions, plus the unpublished framework crate's axum (README) and actix-web handlers with their own tests. `examples/README.md` indexes them. The README's pre-release notice, network notes (SOCKS proxies unsupported and Linux CA bundles) and snippets follow the contract, including the safe-resend region. `tools/run_examples.py`, `tools/run_handlers.py`, `tools/package_test.py` and `tools/harness.py` run them and the packaging test against the conformance mock server.
- The SDK's v1 surface is implemented rather than a panic stub: the client, configuration, requests and operations, the wait helper and pager, typed models and open enums, error classification and messages, retries and deadlines, webhook verification, the built-in reqwest transport (with its own multi-member gzip decoding) and the test helpers. The in-crate conformance runner runs every scenario and webhook vector in-process and through the mock server, with the results checked against the manifest and one committed jiff timestamp-range skip. Additional tests cover internal edge branches and the production seams, and `tools/check-coverage.py` enforces the 90% overall and 100% webhook/retry/error file floors with reasoned exclusions. Feature-gated builds compile with every feature combination.
- The conformance submodule moves to `contract-v1.10.1`; the README states the Rust network defaults
  for the reqwest transport.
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

- The conformance submodule moves from contract-v1.7.0 to the contract-v1.9.0 tag. The checks pass
  unchanged: the Go-only `APIError.Unwrap` name and the new error scenarios need no public surface
  here, and the stub still has no conformance runner. The doc comments state the new rules: only a
  5xx (500 through 599) status is a server error, a leading UTF-8 byte order mark stays in
  `Error::body_excerpt`, an offset conversion outside years 0001 through 9999 counts as a missing
  timestamp, a typed 409 conflict sleep that returns late stops before another POST and keeps the
  409 message when the last response was that typed 409, and `wait_for_search` with a deadline
  already passed before its first `GET` sends nothing and ends its `SearchWaitTimeout` message with
  `suffix.notSent`.
- The conformance submodule moves from contract-v1.6.0 to the contract-v1.7.0 tag. The checks pass unchanged. The doc
  comments of `Error::is_retryable` and `Client::perform_search` and the README say that a typed `not_found` from a
  poll of `perform_search` gets no "Search {id} was created" sentence, because the search is gone, and stays not
  retryable. The other two v1.7.0 corrections need nothing: `suffix.notSent` is for a call with a deadline option and
  Rust's `get_account` has none, and `Unwrap` is Go's. The stub still has no runner, so the changed scenarios
  (`lifecycle/poll-fails-after-retried-post`, `faults/failures-on-perform-search-poll#typed-404`) can't run yet.
- The conformance submodule moves from contract-v1.3.2 to the contract-v1.6.0 tag, and the doc comments and the README
  state its new rules. The names check, the README check, the snippet check, the shared-block sync and the release
  template check pass unchanged: the SDK has no `release.yml` yet, so the shared `finish-notes` `GO_SUM` and
  `install-gh` changes of v1.3.4 and v1.4.0 (`install-gh` is for the tag-is-publish SDKs, Go and PHP) need no block
  here. The rules: `start_search` has no wait bound of its own (v1.3.3); a poll's 429 without a usable `Retry-After`
  backs off by the 429s that poll has had in a row and doesn't count against `max_retries` (v1.5.0); an error
  `perform_search` raises once the search ID is known is never retryable and its message adds the "Search {id} was
  created" sentence, while `wait_for_search` keeps the kind's own value (v1.6.0); a base URL with an empty port is
  refused (v1.6.0). The stub's bodies still panic and the repo has no conformance runner, so none of the new or
  changed scenarios (`lifecycle/start-search-has-no-wait-bound`, `requests/empty-idempotency-key`,
  `rate-limits/poll-429-backoff-grows`, `lifecycle/perform-search-poll-error-is-not-retryable`, the two
  `requests/base-url-refused` empty-port cases) can run yet; the implementation prompt has to follow them.
- `testing::SAMPLE_WEBHOOK_BODY` holds the contract's sample body, exactly the bytes of the conformance suite's
  `full-success-depth-3-v1.1.json` (contract v1.3.0, `helpers/sample-webhook-body`), in place of an empty string, and
  its doc comment says it is a live search. A test compares it with the suite's file byte for byte.
- The conformance submodule moves from contract-v1.1.18 to the contract-v1.3.2 tag. The names check, the README
  check and the snippet check pass unchanged; the doc comments state the contract's new rules: the base URLs and
  option values `ClientBuilder::build` refuses (a zero `request_timeout`, a `user_agent_suffix` that isn't printable
  ASCII), API keys with a character outside printable ASCII, identical terms refused with a 422 (the
  `perform_search`, `start_search` and `queries` comments said the server merges them), the classes a `deadline` or
  `wait_timeout` ends a call with and the first `GET` of `wait_for_search`, which `wait_timeout` doesn't cap, any 429
  being `RateLimit`, the `Retry-After` clamp, the timestamp, `replayed` and repeated-header rules, the BOM and `id`
  cases of `UnexpectedResponse` and `WebhookMalformedBody`, and the webhook check order and signing-key rule. The
  `Client` comment and the README say to bound a call without a `deadline` option with `tokio::time::timeout`.
- The `configuration` example says why it turns retries off, as `snippets.py check` asks since contract v1.1.19.
- The README follows the new template of the conformance contract (v1.1.18): eleven short sections
  led by tasks, in the order and the wording of the other SDKs' READMEs. The Cargo features, the large-body figures,
  the blocking times, the network notes, the webhook delivery facts and the retry and queue-job notes leave it for the
  SDK's docs page; the support policy and the release verification move to SECURITY.md as "Supported versions" and
  "Verifying a release". The README no longer links an `llms.txt`.
- Every runnable README block is still an example region. New, as examples of the SDK's own crate beside
  `quickstart.rs`: `search_options.rs`, `start_and_wait.rs`, `catch_errors.rs`, `idempotency_key.rs`,
  `configuration.rs` and `sign_webhook.rs`. They build and lint, but the stub can't run them. `sign_webhook` is listed
  in `Cargo.toml` with `required-features = ["webhooks"]`, so the examples still build without the default features.
  `quickstart.rs` matches the TypeScript SDK's quick start: its term, language, region and printed lines.
- The conformance submodule moves from contract-v1.1.15 to the contract-v1.1.18 tag, which holds this template, its
  README check and the mock sessions of the new examples.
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
