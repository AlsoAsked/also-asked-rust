//! Client for the [AlsoAsked API](https://developers.alsoasked.com): perform searches of the
//! questions Google's People Also Ask boxes show, read the search history and verify webhook
//! events.
//!
//! Create a [`Client`] with [`Client::from_env`], which reads `ALSOASKED_API_KEY`, then call its
//! methods inside a Tokio runtime. Every error is an [`Error`]; branch on [`Error::kind`].
#![deny(missing_docs, unreachable_pub)]
#![deny(
    clippy::unwrap_used,
    clippy::expect_used,
    clippy::panic,
    clippy::print_stdout,
    clippy::print_stderr,
    clippy::indexing_slicing,
    clippy::string_slice,
    clippy::unwrap_in_result,
    clippy::panic_in_result_fn
)]

#[cfg(all(
    feature = "client",
    not(any(feature = "rustls", feature = "native-tls"))
))]
compile_error!(
    "The `client` feature needs a TLS backend: enable `rustls` or `native-tls`, or disable `client` and depend on reqwest with a TLS feature for the client you inject with `http_client`."
);

mod client;
mod config;
#[cfg(all(test, feature = "webhooks", feature = "client"))]
mod conformance;
mod decode;
mod defaults;
mod engine;
mod enums;
mod error;
mod exchange;
mod failures;
mod idempotency;
mod json;
mod locales;
mod messages;
mod models;
mod operations;
mod pager;
mod reply;
mod request;
mod retry;
mod seams;
mod search;
mod time;
mod transport;
#[cfg(feature = "webhooks")]
mod webhook;

#[cfg(feature = "webhooks")]
pub mod testing;

pub use client::{Client, ClientBuilder};
pub use enums::{
    Environment, PlanType, QueryStatus, SearchStatus, WebhookEventType, WebhookFormat,
    WebhookVerificationReason,
};
pub use error::{Error, ErrorKind};
pub use idempotency::IdempotencyKey;
pub use locales::{Language, Region};
pub use models::{
    Account, Coordinates, FieldError, Query, RateLimit, ResponseMeta, Search, SearchPage,
    SearchResult, SearchSummary, WebhookEvent,
};
pub use pager::SearchPager;
pub use request::{PerformSearchRequest, SearchInputs, StartSearchRequest, WaitForSearchRequest};
pub use reqwest;
#[cfg(feature = "webhooks")]
pub use webhook::verify_webhook;

#[cfg(test)]
mod tests {
    use super::{Language, Region, SearchStatus};

    #[test]
    fn locale_constants_hold_the_wire_codes() {
        assert_eq!(Language::ZH_CN.as_str(), "zh-CN");
        assert_eq!(Language::IW.as_str(), "iw");
        assert_eq!(Region::GB.as_str(), "gb");
        assert_eq!(SearchStatus::NO_RESULTS.as_str(), "no_results");
    }
}
