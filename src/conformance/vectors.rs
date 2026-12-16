//! Webhook vectors and their raw observations for the central checker.

use jiff::Timestamp;
use serde_json::{Map, Value};

use crate::conformance::corpus::{base64_decode, number_of, vector_key};
use crate::conformance::normalise;
use crate::conformance::runner::{observe_error_outcome, value_outcome};
use crate::{Error, WebhookEvent};

/// Turns a scenario timestamp in seconds into a timestamp.
pub(crate) fn timestamp_from_seconds(value: f64) -> Timestamp {
    let seconds = value.trunc();
    let nanos = ((value - seconds) * 1_000_000_000.0).round();
    let seconds = seconds_to_i64(seconds);
    let nanos = nanos_to_i32(nanos);
    Timestamp::new(seconds, nanos).unwrap_or(Timestamp::UNIX_EPOCH)
}

fn seconds_to_i64(value: f64) -> i64 {
    #[expect(
        clippy::as_conversions,
        clippy::cast_possible_truncation,
        reason = "scenario timestamps are small integral numbers of seconds"
    )]
    {
        value as i64
    }
}

fn nanos_to_i32(value: f64) -> i32 {
    #[expect(
        clippy::as_conversions,
        clippy::cast_possible_truncation,
        reason = "a fractional second's nanoseconds fit in i32"
    )]
    {
        value as i32
    }
}

/// Runs one webhook vector through the raw-bytes form.
pub(crate) fn verify_vector(vector: &Value) -> Result<WebhookEvent, Error> {
    let body = vector
        .get("body")
        .and_then(|body| body.get("base64"))
        .and_then(Value::as_str)
        .map(base64_decode)
        .unwrap_or_default();
    let key = vector_key(vector);
    let mut headers = http::HeaderMap::new();
    if let Some(pairs) = vector.get("headers").and_then(Value::as_array) {
        for pair in pairs {
            let Some(name) = pair.get(0).and_then(Value::as_str) else {
                continue;
            };
            let Some(value) = pair.get(1).and_then(Value::as_str) else {
                continue;
            };
            if let Ok(header_value) = http::HeaderValue::from_bytes(value.as_bytes())
                && let Ok(header_name) = http::header::HeaderName::from_bytes(name.as_bytes())
            {
                headers.append(header_name, header_value);
            }
        }
    }
    let now = vector
        .get("now")
        .and_then(number_of)
        .map_or(Timestamp::UNIX_EPOCH, timestamp_from_seconds);
    crate::webhook::verify_webhook_at(&body, &headers, &key, now)
}

/// Runs one webhook vector and returns the raw observation the central checker reads.
pub(crate) fn observe_vector(vector: &Value) -> Value {
    let expect = vector.get("expect").cloned().unwrap_or(Value::Null);
    let outcome = match verify_vector(vector) {
        Ok(event) => value_outcome(
            normalise::event(&event),
            "WebhookEvent",
            None,
            vec![format!("{event:?}")],
            expect.get("event"),
        ),
        Err(error) => observe_error_outcome(&error, expect.get("error")),
    };
    let mut observation = Map::new();
    observation.insert("kind".to_owned(), Value::String("vector".to_owned()));
    observation.insert("pass".to_owned(), Value::String("in-process".to_owned()));
    observation.insert("outcome".to_owned(), outcome);
    Value::Object(observation)
}
