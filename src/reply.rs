//! Reading HTTP responses: metadata, rate limits, `Retry-After` and the typed error body.

use core::time::Duration;
use std::sync::OnceLock;

use bytes::Bytes;
use jiff::Timestamp;
use serde_json::Value;

use crate::IdempotencyKey;
use crate::decode::{TypedBody, typed_body};
use crate::defaults::{MAX_EXACT_INTEGER, MAX_RESET_SECONDS, MAX_RETRY_AFTER_SECONDS};
use crate::json::{parse_digit_i64, redact};
use crate::models::{RateLimit, ResponseMeta};
use crate::time::{format_timestamp_seconds, parse_imf_fixdate};

/// One HTTP response, with its body buffered, and when it arrived.
#[derive(Clone)]
pub(crate) struct Reply {
    pub status: u16,
    pub headers: http::HeaderMap,
    pub body: Bytes,
    pub arrived_at: Timestamp,
    pub typed: OnceLock<TypedBody>,
}

impl Reply {
    /// A header that occurred exactly once, as ASCII text.
    pub(crate) fn header(&self, name: &str) -> Option<&str> {
        let mut values = self.headers.get_all(name).iter();
        let first = values.next()?;
        if values.next().is_some() {
            return None;
        }
        first.to_str().ok()
    }

    /// An identifier header: called only once with a value that isn't empty and has no comma.
    pub(crate) fn identifier(&self, name: &str) -> Option<&str> {
        let value = self.header(name)?;
        if value.is_empty() || value.contains(',') {
            None
        } else {
            Some(value)
        }
    }

    /// The `CF-Ray` header, or for a 300+ response its Cloudflare JSON body's `ray_id`.
    pub(crate) fn observed_ray_id(&self) -> Option<String> {
        if let Some(value) = self.identifier("CF-Ray") {
            return Some(value.to_owned());
        }
        if self.status < 300 {
            return None;
        }
        let typed = self.typed();
        typed
            .object
            .as_ref()
            .and_then(|object| object.get("ray_id"))
            .and_then(Value::as_str)
            .filter(|value| !value.is_empty() && !value.contains(','))
            .map(str::to_owned)
    }

    /// The body as an error body: its string `status`, if any, and its object, if any.
    pub(crate) fn typed(&self) -> &TypedBody {
        self.typed.get_or_init(|| typed_body(&self.body))
    }

    /// Whether the status is a 3xx, which the SDK never follows.
    pub(crate) const fn is_redirect(&self) -> bool {
        self.status >= 300 && self.status < 400
    }

    /// The `Content-Encoding` a successful, non-empty response still carries, if any.
    pub(crate) fn undecoded_encoding(&self) -> Option<String> {
        if !(200..300).contains(&self.status) || self.body.is_empty() {
            return None;
        }
        self.header("Content-Encoding")
            .map(|value| value.trim().to_owned())
            .filter(|value| !value.is_empty())
    }

    /// The metadata of this response.
    pub(crate) fn meta(&self, key: Option<&IdempotencyKey>, replayed: bool) -> ResponseMeta {
        ResponseMeta {
            request_id: self.identifier("X-Request-Id").map(str::to_owned),
            ray_id: self.observed_ray_id(),
            credits: integer_header(self, "X-AlsoAsked-Credits", MAX_EXACT_INTEGER),
            rate_limit: rate_limit(self),
            idempotency_key: key.cloned(),
            replayed,
        }
    }

    /// The parsed `Retry-After` wait, measured from receipt, clamped to 0 through 365 days.
    pub(crate) fn retry_after(&self, now: Timestamp) -> Option<Duration> {
        let value = self.header("Retry-After")?;
        let clamped = if !value.is_empty() && value.bytes().all(|byte| byte.is_ascii_digit()) {
            parse_digit_i64(value, MAX_RETRY_AFTER_SECONDS).unwrap_or(MAX_RETRY_AFTER_SECONDS)
        } else {
            let retry_at = parse_imf_fixdate(value)?;
            let date = self
                .header("Date")
                .and_then(parse_imf_fixdate)
                .unwrap_or_else(|| now.as_second());
            let difference = retry_at.checked_sub(date)?;
            difference.clamp(0, MAX_RETRY_AFTER_SECONDS)
        };
        Some(Duration::from_secs(seconds_for_duration(clamped)))
    }

    /// The `Idempotent-Replayed` flag: trimmed of spaces and tabs, `true` in any case.
    pub(crate) fn replayed(&self) -> bool {
        let value = self.header("Idempotent-Replayed").unwrap_or("");
        let trimmed = value.trim_matches([' ', '\t']);
        trimmed.eq_ignore_ascii_case("true")
    }

    /// A body excerpt with the API key redacted.
    pub(crate) fn body_excerpt(&self, secret: &str) -> String {
        crate::json::body_excerpt(&self.body, secret)
    }

    /// The response's `Content-Type`, redacted.
    pub(crate) fn content_type(&self, secret: &str) -> Option<String> {
        self.header("Content-Type")
            .map(|value| redact(value, secret))
    }
}

fn integer_header(reply: &Reply, name: &str, max: i64) -> Option<i64> {
    parse_digit_i64(reply.header(name)?, max)
}

fn seconds_for_duration(seconds: i64) -> u64 {
    seconds.cast_unsigned()
}

fn rate_limit(reply: &Reply) -> Option<RateLimit> {
    let limit = integer_header(reply, "X-RateLimit-Limit", MAX_EXACT_INTEGER)?;
    let remaining = integer_header(reply, "X-RateLimit-Remaining", MAX_EXACT_INTEGER)?;
    let reset = integer_header(reply, "X-RateLimit-Reset", MAX_RESET_SECONDS)?;
    let reset_at = Timestamp::from_second(reset).ok()?;
    Some(RateLimit {
        limit,
        remaining,
        reset_at,
    })
}

/// Formats a timestamp for a message, to the second in UTC.
pub(crate) fn message_time(timestamp: Timestamp) -> String {
    format_timestamp_seconds(timestamp)
}
