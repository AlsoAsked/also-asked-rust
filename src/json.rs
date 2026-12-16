//! JSON parsing and the lenient scalar readers the contract's decoding rules require.

use std::collections::BTreeMap;

use serde::Deserialize;
use serde_json::value::RawValue;

use crate::defaults::BODY_EXCERPT_LENGTH;

/// A JSON object with its keys in byte order.
pub(crate) type Map = BTreeMap<String, JsonValue>;

/// A JSON value whose number leaves keep the exact token from the body.
#[derive(Clone, Debug)]
pub(crate) enum JsonValue {
    Null,
    Bool(bool),
    Number(String),
    String(String),
    Array(Vec<JsonValue>),
    Object(Map),
}

impl JsonValue {
    pub(crate) fn as_str(&self) -> Option<&str> {
        match self {
            Self::String(text) => Some(text),
            _ => None,
        }
    }

    pub(crate) fn as_bool(&self) -> Option<bool> {
        match self {
            Self::Bool(value) => Some(*value),
            _ => None,
        }
    }

    pub(crate) fn as_array(&self) -> Option<&[Self]> {
        match self {
            Self::Array(items) => Some(items),
            _ => None,
        }
    }

    pub(crate) fn as_object(&self) -> Option<&Map> {
        match self {
            Self::Object(object) => Some(object),
            _ => None,
        }
    }

    pub(crate) fn is_null(&self) -> bool {
        matches!(self, Self::Null)
    }

    pub(crate) fn is_string(&self) -> bool {
        matches!(self, Self::String(_))
    }

    pub(crate) fn is_array(&self) -> bool {
        matches!(self, Self::Array(_))
    }

    pub(crate) fn as_number_token(&self) -> Option<&str> {
        match self {
            Self::Number(token) => Some(token),
            _ => None,
        }
    }

    pub(crate) fn as_f64(&self) -> Option<f64> {
        self.as_number_token()?.parse().ok()
    }

    /// Canonical JSON text: object keys sorted, no whitespace, numbers as their exact tokens.
    pub(crate) fn canonical(&self) -> String {
        match self {
            Self::Null => "null".to_owned(),
            Self::Bool(true) => "true".to_owned(),
            Self::Bool(false) => "false".to_owned(),
            Self::Number(token) => token.clone(),
            Self::String(text) => serde_json::to_string(text).unwrap_or_default(),
            Self::Array(items) => {
                let mut text = String::from("[");
                for (index, item) in items.iter().enumerate() {
                    if index > 0 {
                        text.push(',');
                    }
                    text.push_str(&item.canonical());
                }
                text.push(']');
                text
            }
            Self::Object(object) => {
                let mut text = String::from("{");
                for (index, (key, item)) in object.iter().enumerate() {
                    if index > 0 {
                        text.push(',');
                    }
                    text.push_str(&serde_json::to_string(key).unwrap_or_default());
                    text.push(':');
                    text.push_str(&item.canonical());
                }
                text.push('}');
                text
            }
        }
    }
}

impl From<serde_json::Value> for JsonValue {
    fn from(value: serde_json::Value) -> Self {
        match value {
            serde_json::Value::Null => Self::Null,
            serde_json::Value::Bool(value) => Self::Bool(value),
            serde_json::Value::Number(number) => Self::Number(number.to_string()),
            serde_json::Value::String(text) => Self::String(text),
            serde_json::Value::Array(items) => {
                Self::Array(items.into_iter().map(Into::into).collect())
            }
            serde_json::Value::Object(object) => Self::Object(
                object
                    .into_iter()
                    .map(|(key, value)| (key, value.into()))
                    .collect(),
            ),
        }
    }
}

impl core::fmt::Display for JsonValue {
    fn fmt(&self, f: &mut core::fmt::Formatter<'_>) -> core::fmt::Result {
        f.write_str(&self.canonical())
    }
}

impl<'de> Deserialize<'de> for JsonValue {
    fn deserialize<D: serde::Deserializer<'de>>(deserializer: D) -> Result<Self, D::Error> {
        let raw = Box::<RawValue>::deserialize(deserializer)?;
        parse_raw(raw.get()).map_err(serde::de::Error::custom)
    }
}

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
pub(crate) fn parse_json(body: &[u8]) -> Result<JsonValue, DecodeError> {
    if body.is_empty() {
        return Err(DecodeError::new("empty body"));
    }
    if body.starts_with(&[0xef, 0xbb, 0xbf]) {
        return Err(DecodeError::new("body starts with a byte order mark"));
    }
    let raw = serde_json::from_slice::<Box<RawValue>>(body)
        .map_err(|error| DecodeError::new(format!("body isn't JSON: {error}")))?;
    parse_raw(raw.get())
}

/// Parses already-validated JSON text, preserving number tokens.
fn parse_raw(text: &str) -> Result<JsonValue, DecodeError> {
    let mut parser = Parser {
        text,
        bytes: text.as_bytes(),
        pos: 0,
    };
    parser.skip_whitespace();
    let value = parser.value()?;
    parser.skip_whitespace();
    if parser.pos != parser.bytes.len() {
        // coverage: unreachable: serde_json has already validated the body before the exact-token pass
        return Err(DecodeError::new("trailing characters after the JSON value"));
    }
    Ok(value)
}

struct Parser<'a> {
    text: &'a str,
    bytes: &'a [u8],
    pos: usize,
}

impl Parser<'_> {
    fn skip_whitespace(&mut self) {
        while self
            .bytes
            .get(self.pos)
            .is_some_and(|byte| matches!(byte, b' ' | b'\t' | b'\n' | b'\r'))
        {
            self.pos += 1;
        }
    }

    fn value(&mut self) -> Result<JsonValue, DecodeError> {
        self.skip_whitespace();
        match self.bytes.get(self.pos).copied() {
            Some(b'{') => self.object(),
            Some(b'[') => self.array(),
            Some(b'"') => self.string().map(JsonValue::String),
            Some(b't') => self.literal("true", JsonValue::Bool(true)),
            Some(b'f') => self.literal("false", JsonValue::Bool(false)),
            Some(b'n') => self.literal("null", JsonValue::Null),
            Some(b'-' | b'0'..=b'9') => self.number(),
            // Note: serde_json has already validated the body before the exact-token pass
            // coverage: unreachable: serde_json has already validated the body before the exact-token pass
            _ => Err(DecodeError::new("unexpected JSON token")),
        }
    }

    fn literal(&mut self, text: &str, value: JsonValue) -> Result<JsonValue, DecodeError> {
        if self.text.get(self.pos..self.pos + text.len()) == Some(text) {
            self.pos += text.len();
            Ok(value)
        } else {
            // Note: serde_json has already validated the body before the exact-token pass
            // coverage: unreachable: serde_json has already validated the body before the exact-token pass
            Err(DecodeError::new("unexpected JSON literal"))
        }
    }

    fn string(&mut self) -> Result<String, DecodeError> {
        let start = self.pos;
        self.pos += 1;
        loop {
            match self.bytes.get(self.pos).copied() {
                Some(b'\\') => self.pos += 2,
                Some(b'"') => {
                    self.pos += 1;
                    break;
                }
                Some(_) => self.pos += 1,
                // Note: serde_json has already validated the body before the exact-token pass
                // coverage: unreachable: serde_json has already validated the body before the exact-token pass
                None => return Err(DecodeError::new("unterminated JSON string")),
            }
        }
        let token = self
            .text
            .get(start..self.pos)
// Note: serde_json has already validated the body before the exact-token pass
            // coverage: unreachable: serde_json has already validated the body before the exact-token pass
            .ok_or_else(|| DecodeError::new("invalid JSON string"))?;
        serde_json::from_str::<String>(token)
// Note: serde_json has already validated the body before the exact-token pass
            // coverage: unreachable: serde_json has already validated the body before the exact-token pass
            .map_err(|error| DecodeError::new(format!("invalid JSON string: {error}")))
    }

    fn number(&mut self) -> Result<JsonValue, DecodeError> {
        let start = self.pos;
        while self
            .bytes
            .get(self.pos)
            .is_some_and(|byte| !matches!(byte, b' ' | b'\t' | b'\n' | b'\r' | b',' | b']' | b'}'))
        {
            self.pos += 1;
        }
        let token = self
            .text
            .get(start..self.pos)
// Note: serde_json has already validated the body before the exact-token pass
            // coverage: unreachable: serde_json has already validated the body before the exact-token pass
            .ok_or_else(|| DecodeError::new("invalid JSON number"))?;
        Ok(JsonValue::Number(token.to_owned()))
    }

    fn array(&mut self) -> Result<JsonValue, DecodeError> {
        self.pos += 1;
        let mut items = Vec::new();
        self.skip_whitespace();
        if self.bytes.get(self.pos) == Some(&b']') {
            self.pos += 1;
            return Ok(JsonValue::Array(items));
        }
        loop {
            items.push(self.value()?);
            self.skip_whitespace();
            match self.bytes.get(self.pos).copied() {
                Some(b',') => self.pos += 1,
                Some(b']') => {
                    self.pos += 1;
                    return Ok(JsonValue::Array(items));
                }
                // Note: serde_json has already validated the body before the exact-token pass
                // coverage: unreachable: serde_json has already validated the body before the exact-token pass
                _ => return Err(DecodeError::new("invalid JSON array")),
            }
        }
    }

    fn object(&mut self) -> Result<JsonValue, DecodeError> {
        self.pos += 1;
        let mut object = Map::new();
        self.skip_whitespace();
        if self.bytes.get(self.pos) == Some(&b'}') {
            self.pos += 1;
            return Ok(JsonValue::Object(object));
        }
        loop {
            self.skip_whitespace();
            if self.bytes.get(self.pos) != Some(&b'"') {
                // Note: serde_json has already validated the body before the exact-token pass
                // coverage: unreachable: serde_json has already validated the body before the exact-token pass
                return Err(DecodeError::new("invalid JSON object key"));
            }
            let key = self.string()?;
            self.skip_whitespace();
            if self.bytes.get(self.pos) != Some(&b':') {
                // Note: serde_json has already validated the body before the exact-token pass
                // coverage: unreachable: serde_json has already validated the body before the exact-token pass
                return Err(DecodeError::new("invalid JSON object"));
            }
            self.pos += 1;
            let value = self.value()?;
            object.insert(key, value);
            self.skip_whitespace();
            match self.bytes.get(self.pos).copied() {
                Some(b',') => self.pos += 1,
                Some(b'}') => {
                    self.pos += 1;
                    return Ok(JsonValue::Object(object));
                }
                // Note: serde_json has already validated the body before the exact-token pass
                // coverage: unreachable: serde_json has already validated the body before the exact-token pass
                _ => return Err(DecodeError::new("invalid JSON object")),
            }
        }
    }
}

/// Reads a JSON string.
pub(crate) fn as_text(value: Option<&JsonValue>) -> String {
    value
        .and_then(JsonValue::as_str)
        .map_or_else(String::new, str::to_owned)
}

/// Reads an optional JSON string.
pub(crate) fn as_optional_text(value: Option<&JsonValue>) -> Option<String> {
    value.and_then(JsonValue::as_str).map(str::to_owned)
}

/// Reads a JSON boolean, or `None` for anything else.
pub(crate) fn as_boolean(value: Option<&JsonValue>) -> Option<bool> {
    value.and_then(JsonValue::as_bool)
}

/// Reads a JSON list, or an empty list for a missing or non-list value.
pub(crate) fn as_list(value: Option<&JsonValue>) -> &[JsonValue] {
    value
        .and_then(JsonValue::as_array)
        .map_or(&[], |items| items)
}

/// Reads a JSON number as an `f64`, accepting only a finite result.
pub(crate) fn as_finite_number(value: Option<&JsonValue>) -> Option<f64> {
    let parsed = value?.as_f64()?;
    parsed.is_finite().then_some(parsed)
}

/// Reads an integer field from its exact JSON number token.
///
/// A wrong type, a fractional value or a value outside `min..limit` returns `None`, which decodes
/// like a missing field.
pub(crate) fn as_integer_in_range(
    value: Option<&JsonValue>,
    min: i128,
    limit: i128,
) -> Option<i64> {
    let token = value?.as_number_token()?;
    let exact = exact_integer(token)?;
    if exact < min || exact >= limit {
        return None;
    }
    i64::try_from(exact).ok()
}

/// Reads an int32 field.
pub(crate) fn as_int32(value: Option<&JsonValue>) -> Option<i32> {
    let value = as_integer_in_range(value, -2_147_483_648, 2_147_483_648)?;
    i32::try_from(value).ok()
}

/// Reads an int64 field.
pub(crate) fn as_int64(value: Option<&JsonValue>) -> Option<i64> {
    as_integer_in_range(value, -9_223_372_036_854_775_808, 9_223_372_036_854_775_808)
}

/// Reads a scalar list item as text, with a wrong type decoding to the empty string.
pub(crate) fn list_text(value: &JsonValue) -> String {
    value.as_str().map_or_else(String::new, str::to_owned)
}

/// Reads a scalar list item as an int32, with a wrong type decoding to zero.
pub(crate) fn list_int32(value: &JsonValue) -> i32 {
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
