//! JSON parsing and the lenient scalar readers the contract's decoding rules require.

use serde_json::{Map as JsonObject, Value};

use crate::defaults::BODY_EXCERPT_LENGTH;

/// The JSON object type used by the error and decoding helpers.
pub(crate) type Map = JsonObject<String, Value>;

/// A complete body that doesn't decode into the model the call needs.
#[derive(Debug)]
pub(crate) struct DecodeError {
    pub message: String,
}

impl DecodeError {
    pub(crate) fn new(message: impl Into<String>) -> Self {
        Self {
            message: message.into(),
        }
    }
}

impl core::fmt::Display for DecodeError {
    fn fmt(&self, f: &mut core::fmt::Formatter<'_>) -> core::fmt::Result {
        f.write_str(&self.message)
    }
}

impl std::error::Error for DecodeError {}

/// Parses a response body's JSON; a leading UTF-8 byte order mark is not JSON text.
pub(crate) fn parse_json(body: &[u8]) -> Result<Value, DecodeError> {
    if body.is_empty() {
        return Err(DecodeError::new("empty body"));
    }
    if body.starts_with(&[0xef, 0xbb, 0xbf]) {
        return Err(DecodeError::new("body starts with a byte order mark"));
    }
    serde_json::from_slice(body)
        .map_err(|error| DecodeError::new(format!("body isn't JSON: {error}")))
}

/// Reads a JSON string.
pub(crate) fn as_text(value: Option<&Value>) -> String {
    value
        .and_then(Value::as_str)
        .map_or_else(String::new, str::to_owned)
}

/// Reads an optional JSON string.
pub(crate) fn as_optional_text(value: Option<&Value>) -> Option<String> {
    value.and_then(Value::as_str).map(str::to_owned)
}

/// Reads a JSON boolean, or `None` for anything else.
pub(crate) fn as_boolean(value: Option<&Value>) -> Option<bool> {
    value.and_then(Value::as_bool)
}

/// Reads a JSON list, or an empty list for a missing or non-list value.
pub(crate) fn as_list(value: Option<&Value>) -> &[Value] {
    value.and_then(Value::as_array).map_or(&[], Vec::as_slice)
}

/// Reads a JSON number as an `f64`, accepting only a finite result.
pub(crate) fn as_finite_number(value: Option<&Value>) -> Option<f64> {
    value?.as_f64().filter(|parsed| parsed.is_finite())
}

/// Reads an int32 field, or `None` for a wrong type, fraction or out-of-range value.
pub(crate) fn as_int32(value: Option<&Value>) -> Option<i32> {
    i32::try_from(value?.as_i64()?).ok()
}

/// Reads an int64 field, or `None` for a wrong type, fraction or out-of-range value.
pub(crate) fn as_int64(value: Option<&Value>) -> Option<i64> {
    value?.as_i64()
}

/// Reads a scalar list item as text, with a wrong type decoding to the empty string.
pub(crate) fn list_text(value: &Value) -> String {
    value.as_str().map_or_else(String::new, str::to_owned)
}

/// Reads a scalar list item as an int32, with a wrong type decoding to zero.
pub(crate) fn list_int32(value: &Value) -> i32 {
    as_int32(Some(value)).unwrap_or(0)
}

/// Decodes a body as UTF-8 with replacement, keeping a leading byte order mark, and takes the
/// first `BODY_EXCERPT_LENGTH` code points.
pub(crate) fn body_excerpt(body: &[u8], secret: &str) -> String {
    let decoded = String::from_utf8_lossy(body);
    let redacted = redact(&decoded, secret);
    redacted.chars().take(BODY_EXCERPT_LENGTH).collect()
}

/// Replaces a secret in server text with `[redacted]`.
pub(crate) fn redact(text: &str, secret: &str) -> String {
    if secret.is_empty() || !text.contains(secret) {
        return text.to_owned();
    }
    text.replace(secret, "[redacted]")
}

/// Reads a header value that must be ASCII digits and at most `max`.
pub(crate) fn parse_digit_i64(value: &str, max: i64) -> Option<i64> {
    if value.is_empty() || !value.bytes().all(|byte| byte.is_ascii_digit()) {
        return None;
    }
    // Compare as text so an arbitrarily long value never overflows.
    let trimmed = value.trim_start_matches('0');
    if trimmed.is_empty() {
        return Some(0);
    }
    let max_text = max.to_string();
    if trimmed.len() > max_text.len()
        || (trimmed.len() == max_text.len() && trimmed > max_text.as_str())
    {
        return None;
    }
    trimmed.parse().ok()
}
