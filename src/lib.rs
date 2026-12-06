//! Client for the [AlsoAsked API](https://developers.alsoasked.com): perform searches of the
//! questions Google's People Also Ask boxes show, read the search history and verify webhook
//! events.
//!
//! Create a [`Client`] with [`Client::from_env`], which reads `ALSOASKED_API_KEY`, then call its
//! methods inside a Tokio runtime. Every error is an [`Error`]; branch on [`Error::kind`].
//!
//! This is a signature-only stub (pre-release; names may change before 1.0.0): every function
//! panics with "not implemented".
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
#![expect(clippy::unimplemented, reason = "signature-only stub")]

mod client;
mod enums;
mod error;
mod idempotency;
mod locales;
mod models;
mod pager;
mod request;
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
pub use error::{Error, ErrorKind, SearchInputs};
pub use idempotency::IdempotencyKey;
pub use locales::{Language, Region};
pub use models::{
    Account, Coordinates, FieldError, Query, RateLimit, ResponseMeta, Search, SearchPage,
    SearchResult, SearchSummary, WebhookEvent,
};
pub use pager::SearchPager;
pub use request::{PerformSearchRequest, StartSearchRequest, WaitForSearchRequest};
pub use transport::Transport;
#[cfg(feature = "webhooks")]
pub use webhook::verify_webhook;

// The built-in transport and the SDK's sleeps use these; the stub's bodies don't yet.
#[cfg(feature = "rustls")]
use reqwest as _;
use tokio as _;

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
