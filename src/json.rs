//! JSON parsing and the lenient scalar readers the contract's decoding rules require.

use serde_json::Value;

use crate::defaults::BODY_EXCERPT_LENGTH;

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
    serde_json::from_slice::<Value>(body)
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
    value
        .and_then(Value::as_array)
        .map_or(&[], |items| items.as_slice())
}

/// Reads a JSON number as an `f64`, accepting only a finite result.
pub(crate) fn as_finite_number(value: Option<&Value>) -> Option<f64> {
    let number = value?.as_number()?;
    let parsed = number.as_f64()?;
    parsed.is_finite().then_some(parsed)
}

/// Reads an integer field from its exact JSON number token.
///
/// A wrong type, a fractional value or a value outside `min..limit` returns `None`, which decodes
/// like a missing field.
pub(crate) fn as_integer_in_range(value: Option<&Value>, min: i128, limit: i128) -> Option<i64> {
    let number = value?.as_number()?;
    let token = number.to_string();
    let exact = exact_integer(&token)?;
    if exact < min || exact >= limit {
        return None;
    }
    i64::try_from(exact).ok()
}

/// Reads an int32 field.
pub(crate) fn as_int32(value: Option<&Value>) -> Option<i32> {
    let value = as_integer_in_range(value, -2_147_483_648, 2_147_483_648)?;
    i32::try_from(value).ok()
}

/// Reads an int64 field.
pub(crate) fn as_int64(value: Option<&Value>) -> Option<i64> {
    as_integer_in_range(value, -9_223_372_036_854_775_808, 9_223_372_036_854_775_808)
}

/// Reads a scalar list item as text, with a wrong type decoding to the empty string.
pub(crate) fn list_text(value: &Value) -> String {
    value.as_str().map_or_else(String::new, str::to_owned)
}

/// Reads a scalar list item as an int32, with a wrong type decoding to zero.
pub(crate) fn list_int32(value: &Value) -> i32 {
    as_int32(Some(value)).unwrap_or(0)
}

/// Returns the exact mathematical integer value of a JSON number token when it is integral and
/// fits in an `i128`, or `None` when it is fractional or too large.
pub(crate) fn exact_integer(token: &str) -> Option<i128> {
    let (negative, rest) = token
        .strip_prefix('-')
        .map_or((false, token), |rest| (true, rest));
    let (mantissa, exponent_text) = match rest.split_once(['e', 'E']) {
        Some((mantissa, exponent)) => (mantissa, Some(exponent)),
        None => (rest, None),
    };
    let (int_part, fraction) = match mantissa.split_once('.') {
        Some((int_part, fraction)) => (int_part, fraction),
        None => (mantissa, ""),
    };
    if int_part.is_empty()
        || !int_part.bytes().all(|byte| byte.is_ascii_digit())
        || !fraction.bytes().all(|byte| byte.is_ascii_digit())
    {
        return None;
    }
    let exponent: i64 = match exponent_text {
        None => 0,
        Some(text) => {
            if text.is_empty() {
                return None;
            }
            text.parse().ok()?
        }
    };
    let mut digits = String::with_capacity(int_part.len() + fraction.len());
    digits.push_str(int_part);
    digits.push_str(fraction);
    let trimmed = digits.trim_start_matches('0');
    if trimmed.is_empty() {
        return Some(0);
    }
    let mut digits = trimmed.to_owned();
    let scale = exponent - i64::try_from(fraction.len()).ok()?;
    if scale < 0 {
        let needed = usize::try_from(-scale).ok()?;
        if needed > digits.len() {
            return None;
        }
        let split = digits.len() - needed;
        if digits
            .get(split..)
            .unwrap_or("")
            .bytes()
            .any(|byte| byte != b'0')
        {
            return None;
        }
        digits.truncate(split);
    } else if scale > 0 {
        let zeros = usize::try_from(scale).ok()?;
        if digits.len().saturating_add(zeros) > 19 {
            return None;
        }
        digits.extend(core::iter::repeat_n('0', zeros));
    }
    if digits.len() > 19 {
        return None;
    }
    let magnitude: i128 = digits.parse().ok()?;
    Some(if negative { -magnitude } else { magnitude })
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
