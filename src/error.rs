//! The one error type and its kinds.

use core::{fmt, time::Duration};

use jiff::Timestamp;

use crate::{
    Coordinates, FieldError, IdempotencyKey, Language, RateLimit, Region, Search,
    WebhookVerificationReason,
};

/// Every error the SDK returns. Branch on [`Error::kind`]; the accessors return what the failing
/// call saw.
///
/// The message ([`Display`](fmt::Display)) and the `Debug` form never contain the API key or the
/// webhook signing key, and name calls and inputs in this SDK's spelling.
#[expect(
    clippy::error_impl_error,
    reason = "the contract names this type alsoasked::Error (plan section 2.1)"
)]
pub struct Error {
    inner: Box<Inner>,
}

struct Inner {
    kind: ErrorKind,
}

/// What went wrong: one kind per error class of the contract (plan section 2.5).
///
/// Match with a default arm; later minor releases can add kinds.
#[non_exhaustive]
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum ErrorKind {
    /// A bad API key or prefix, an environment that doesn't match the key, a base URL or option
    /// value the builder refuses, a webhook signing key that is empty or whose first or last
    /// character is a space or outside printable ASCII, or an option the transport can't honour.
    /// Fix the configuration; nothing was sent. The message never contains a key or a base URL's
    /// userinfo.
    Configuration,
    /// A call argument failed a local check, named by [`Error::argument`]; nothing was sent.
    InvalidArgument,
    /// Any other response from the API or in front of it: no or an unknown error type, an HTML
    /// page, or a 413.
    Api,
    /// `missing_api_key` or `api_access_disabled` (401), or `invalid_api_key` (403).
    Authentication,
    /// `insufficient_plan` (402): the plan has no API access.
    InsufficientPlan,
    /// `insufficient_credits` (402).
    InsufficientCredits,
    /// `invalid_body` (400).
    BadRequest,
    /// `not_found` (404): the search isn't in the search history.
    NotFound,
    /// `unknown_endpoint` (404): no endpoint at the path; check that the base URL ends with
    /// `/v1.1`.
    UnknownEndpoint,
    /// `method_not_allowed` (405), with [`Error::allow`].
    MethodNotAllowed,
    /// `validation` (422), with [`Error::field_errors`].
    Validation,
    /// `idempotency_key_mismatch` (422): the key was used for a different search.
    IdempotencyKeyMismatch,
    /// `rate_limit_exceeded`, or any 429 whatever its body, whose [`Error::error_type`] keeps the
    /// body's type; [`Error::retry_after`] says how long to wait.
    RateLimit,
    /// `internal_server` (500): the request created no charged search, or its incomplete terms were
    /// refunded.
    Server,
    /// A redirect, or a complete 2xx body that isn't JSON or doesn't decode: one that starts with a
    /// UTF-8 byte order mark, has an `id` that is missing or isn't a JSON string, or has a
    /// `Content-Encoding` the SDK can't decode.
    UnexpectedResponse,
    /// No response after the retries: connect, reset or TLS failure, or a 2xx body cut off
    /// mid-transfer.
    ApiConnection,
    /// `request_timeout`, the body inactivity limit or the deadline ran out with no response.
    ApiTimeout,
    /// `POST /search` ended without a usable response after an attempt that may have created and
    /// charged the search. Resend with the same terms in the same order, the same inputs and
    /// [`Error::idempotency_key`] before [`Error::retry_before`]; never call `perform_search` again
    /// without it.
    SearchOutcomeUnknown,
    /// `wait_timeout` or the deadline passed while the search was still running. Call
    /// `wait_for_search` with [`Error::search_id`]; don't perform the search again.
    SearchWaitTimeout,
    /// The search being waited for was deleted.
    SearchDeleted,
    /// The webhook request isn't authentic or is stale, for [`Error::reason`]. Answer 401.
    WebhookVerification,
    /// The webhook body is authentic but empty, not a JSON object, or can't be decoded: one that
    /// starts with a UTF-8 byte order mark, or whose `event_id` or `id` isn't a JSON string,
    /// included. Answer 2xx and log it.
    WebhookMalformedBody,
    /// The webhook body was larger than [`Error::max_body_bytes`]. Answer 413 and log it.
    WebhookBodyTooLarge,
}

/// The terms and inputs a `POST /search` sent, for a safe resend after
/// [`ErrorKind::SearchOutcomeUnknown`]. Never the headers.
#[non_exhaustive]
#[derive(Clone, Debug)]
pub struct SearchInputs {
    /// The terms, in the order sent.
    pub terms: Vec<String>,
    /// The `language` input, if set.
    pub language: Option<Language>,
    /// The `region` input, if set.
    pub region: Option<Region>,
    /// The `depth` input, if set.
    pub depth: Option<i32>,
    /// The `fresh` input, if set.
    pub fresh: Option<bool>,
    /// The `notify_webhooks` input, if set.
    pub notify_webhooks: Option<bool>,
    /// The `coordinates` input, if set.
    pub coordinates: Option<Coordinates>,
}

impl SearchInputs {
    pub(crate) const fn from_terms(terms: Vec<String>) -> Self {
        Self {
            terms,
            language: None,
            region: None,
            depth: None,
            fresh: None,
            notify_webhooks: None,
            coordinates: None,
        }
    }
}

impl Error {
    /// Returns what went wrong.
    #[must_use]
    pub fn kind(&self) -> ErrorKind {
        self.inner.kind
    }

    /// Returns whether sending this exact call again is safe. Always false for
    /// [`ErrorKind::SearchOutcomeUnknown`]: resend with its idempotency key instead.
    ///
    /// Also false, whatever the kind, for an error `perform_search` raises once the search exists
    /// (a poll failed after the `POST`'s 2xx; [`Error::search_id`] has the ID), because calling it
    /// again would create and charge a second search. Its message says so, after the kind's own
    /// text: `Search {id} was created. To keep waiting for it, call wait_for_search("{id}"); don't
    /// perform it again.` Call [`Client::wait_for_search`](crate::Client::wait_for_search) instead:
    /// its errors, and those of every other call, keep the kind's own value.
    ///
    /// A typed `not_found` ([`ErrorKind::NotFound`]) from a poll of `perform_search` gets no such
    /// sentence, because the search is gone from the history and waiting for it would fail again;
    /// it is still false.
    #[must_use]
    pub fn is_retryable(&self) -> bool {
        unimplemented!()
    }

    /// Returns the error type from the response body's `status`, such as `validation`.
    #[must_use]
    pub fn error_type(&self) -> Option<&str> {
        unimplemented!()
    }

    /// Returns the HTTP status of the last response.
    #[must_use]
    pub fn status_code(&self) -> Option<http::StatusCode> {
        unimplemented!()
    }

    /// Returns the field errors of a validation error, with wire field names; empty otherwise.
    #[must_use]
    pub fn field_errors(&self) -> &[FieldError] {
        unimplemented!()
    }

    /// Returns the last `X-Request-Id` that had a value; give it to support.
    #[must_use]
    pub fn request_id(&self) -> Option<&str> {
        unimplemented!()
    }

    /// Returns the last Ray ID, from `CF-Ray` or a Cloudflare error body.
    #[must_use]
    pub fn ray_id(&self) -> Option<&str> {
        unimplemented!()
    }

    /// Returns every request ID the failing request's attempts saw, in order.
    #[must_use]
    pub fn request_ids(&self) -> &[String] {
        unimplemented!()
    }

    /// Returns every Ray ID the failing request's attempts saw, in order.
    #[must_use]
    pub fn ray_ids(&self) -> &[String] {
        unimplemented!()
    }

    /// Returns how many attempts the failing request sent.
    #[must_use]
    pub fn attempts(&self) -> Option<u32> {
        unimplemented!()
    }

    /// Returns the last response's `Retry-After` as a wait from when it arrived, clamped to 0 to 365
    /// days; `None` when it had none or it was unparsable.
    #[must_use]
    pub fn retry_after(&self) -> Option<Duration> {
        unimplemented!()
    }

    /// Returns the last response's rate limit, when every `X-RateLimit-*` header was sent once and
    /// usable.
    #[must_use]
    pub fn rate_limit(&self) -> Option<&RateLimit> {
        unimplemented!()
    }

    /// Returns the last response's `X-AlsoAsked-Credits`, when it was sent once and usable.
    #[must_use]
    pub fn credits(&self) -> Option<i64> {
        unimplemented!()
    }

    /// Returns the idempotency key of a failed `POST /search` or wait call.
    #[must_use]
    pub fn idempotency_key(&self) -> Option<&IdempotencyKey> {
        unimplemented!()
    }

    /// Returns the response's `Content-Type`, for an untyped or unexpected response.
    #[must_use]
    pub fn content_type(&self) -> Option<&str> {
        unimplemented!()
    }

    /// Returns the first 500 characters of an untyped or unexpected response's body, with a leading
    /// UTF-8 byte order mark kept.
    #[must_use]
    pub fn body_excerpt(&self) -> Option<&str> {
        unimplemented!()
    }

    /// Returns the search ID, when the call knew it.
    #[must_use]
    pub fn search_id(&self) -> Option<&str> {
        unimplemented!()
    }

    /// Returns the page to resume `iterate_searches` from, after a rate limit.
    #[must_use]
    pub fn page(&self) -> Option<i64> {
        unimplemented!()
    }

    /// Returns the terms and inputs a search sent, for [`ErrorKind::SearchOutcomeUnknown`].
    #[must_use]
    pub fn search_inputs(&self) -> Option<&SearchInputs> {
        unimplemented!()
    }

    /// Returns when the first attempt of a search was sent, for
    /// [`ErrorKind::SearchOutcomeUnknown`].
    #[must_use]
    pub fn first_sent_at(&self) -> Option<Timestamp> {
        unimplemented!()
    }

    /// Returns the time until which a resend with the same key returns the search: 24 hours after
    /// the first attempt.
    #[must_use]
    pub fn retry_before(&self) -> Option<Timestamp> {
        unimplemented!()
    }

    /// Returns the last search seen, for [`ErrorKind::SearchWaitTimeout`].
    #[must_use]
    pub fn last_search(&self) -> Option<&Search> {
        unimplemented!()
    }

    /// Returns why a webhook request was refused, for [`ErrorKind::WebhookVerification`].
    #[must_use]
    pub fn reason(&self) -> Option<WebhookVerificationReason> {
        unimplemented!()
    }

    /// Returns the `Allow` header, for [`ErrorKind::MethodNotAllowed`].
    #[must_use]
    pub fn allow(&self) -> Option<&str> {
        unimplemented!()
    }

    /// Returns the `Location` header of a redirect, for [`ErrorKind::UnexpectedResponse`].
    #[must_use]
    pub fn location(&self) -> Option<&str> {
        unimplemented!()
    }

    /// Returns the body cap that was exceeded, in bytes, for [`ErrorKind::WebhookBodyTooLarge`].
    #[must_use]
    pub fn max_body_bytes(&self) -> Option<u64> {
        unimplemented!()
    }

    /// Returns the argument that failed a local check, for [`ErrorKind::InvalidArgument`].
    #[must_use]
    pub fn argument(&self) -> Option<&str> {
        unimplemented!()
    }
}

impl fmt::Debug for Error {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("Error")
            .field("kind", &self.inner.kind)
            .finish_non_exhaustive()
    }
}

impl fmt::Display for Error {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        let _ = f;
        unimplemented!()
    }
}

impl std::error::Error for Error {}
