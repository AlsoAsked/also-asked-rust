//! Webhook vector checks and the runner's own matcher tests.

use std::collections::HashMap;

use jiff::Timestamp;
use serde_json::Value;

use crate::conformance::checks::check_error;
use crate::conformance::corpus::{Contract, base64_decode, number_of, vector_key};
use crate::conformance::normalise::{self, is_uuid4, matches, missing};
use crate::{Error, WebhookEvent};

fn timestamp_from_seconds(value: f64) -> Timestamp {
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

/// Runs one webhook vector through the raw-bytes form and checks its expectation.
pub(crate) fn check_vector(vector: &Value) -> Vec<String> {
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
    let result = crate::webhook::verify_webhook_at(&body, &headers, &key, now);
    let expect = vector.get("expect").cloned().unwrap_or(Value::Null);
    let secrets = vec![key];
    match result {
        Ok(event) => {
            if let Some(want_error) = expect.get("error") {
                return vec![format!(
                    "expected error {}, got a verified event",
                    want_error
                        .get("class")
                        .and_then(Value::as_str)
                        .unwrap_or("error")
                )];
            }
            let mut failures = Vec::new();
            if let Some(want_event) = expect.get("event") {
                let actual = normalise::event(&event);
                failures.extend(missing(Some(&actual), want_event, "value"));
            }
            failures.extend(check_event_forms(&event, &expect, &secrets));
            failures
        }
        Err(error) => {
            if let Some(want_error) = expect.get("error") {
                let mut failures = check_error(
                    "",
                    &error,
                    want_error,
                    &HashMap::new(),
                    &secrets,
                    Contract::get(),
                );
                failures.extend(check_error_forms(&error, &expect, &secrets));
                failures
            } else {
                vec![format!("unexpected error {}", normalise::error(&error))]
            }
        }
    }
}

fn check_event_forms(event: &WebhookEvent, expect: &Value, secrets: &[String]) -> Vec<String> {
    let mut failures = Vec::new();
    if expect.get("secretsAbsent").and_then(Value::as_bool) == Some(true)
        || expect
            .get("error")
            .and_then(|error| error.get("secretsAbsent"))
            .and_then(Value::as_bool)
            == Some(true)
    {
        let forms = [format!("{event:?}"), normalise::event(event).to_string()];
        for secret in secrets {
            if secret.trim().is_empty() {
                continue;
            }
            if forms
                .iter()
                .any(|form| form.contains(secret) || form.contains(secret.trim()))
            {
                failures.push("secretsAbsent: a secret appears in the event's forms".to_owned());
            }
        }
    }
    failures
}

fn check_error_forms(error: &Error, expect: &Value, secrets: &[String]) -> Vec<String> {
    let mut failures = Vec::new();
    let want = expect.get("error").cloned().unwrap_or(Value::Null);
    if want.get("secretsAbsent").and_then(Value::as_bool) == Some(true) {
        let mut forms = vec![format!("{error}"), format!("{error:?}")];
        let mut source: Option<&(dyn std::error::Error + 'static)> =
            std::error::Error::source(error);
        while let Some(cause) = source {
            forms.push(format!("{cause}"));
            forms.push(format!("{cause:?}"));
            source = cause.source();
        }
        for secret in secrets {
            if secret.trim().is_empty() {
                continue;
            }
            if forms
                .iter()
                .any(|form| form.contains(secret) || form.contains(secret.trim()))
            {
                failures.push("secretsAbsent: a secret appears in the error's forms".to_owned());
            }
        }
    }
    failures
}

/// The named failure of a checker vector, or `None` when the matcher accepts it.
pub(crate) fn checker_vector_failure(vector: &Value) -> Option<String> {
    let expect = vector.get("expect").and_then(Value::as_object)?;
    let actual = vector.get("actual").cloned().unwrap_or(Value::Null);
    let secrets: Vec<String> = vector
        .get("secrets")
        .and_then(Value::as_array)
        .map(|items| {
            items
                .iter()
                .filter_map(Value::as_str)
                .map(str::to_owned)
                .collect()
        })
        .unwrap_or_default();
    for (key, wanted) in expect {
        let problem = compare_vector_key(key, wanted, &actual, &secrets);
        if let Some(problem) = problem {
            return Some(format!("{key}: {problem}"));
        }
    }
    None
}

#[expect(
    clippy::too_many_lines,
    reason = "the checker vector matcher handles every expectation key in one dispatch"
)]
fn compare_vector_key(
    key: &str,
    wanted: &Value,
    actual: &Value,
    secrets: &[String],
) -> Option<String> {
    match key {
        "secretsAbsent" => {
            let forms: Vec<String> = actual
                .get("strings")
                .and_then(Value::as_array)
                .map(|items| {
                    items
                        .iter()
                        .filter_map(Value::as_str)
                        .map(str::to_owned)
                        .collect()
                })
                .unwrap_or_default();
            for secret in secrets {
                if secret.trim().is_empty() {
                    continue;
                }
                if forms
                    .iter()
                    .any(|form| form.contains(secret) || form.contains(secret.trim()))
                {
                    return Some("a secret appears".to_owned());
                }
            }
            None
        }
        "stringFormsOmit" => {
            let forms: Vec<String> = actual
                .get("strings")
                .and_then(Value::as_array)
                .map(|items| {
                    items
                        .iter()
                        .filter_map(Value::as_str)
                        .map(str::to_owned)
                        .collect()
                })
                .unwrap_or_default();
            for omission in wanted
                .as_array()
                .into_iter()
                .flatten()
                .filter_map(Value::as_str)
            {
                if forms.iter().any(|form| form.contains(omission)) {
                    return Some(format!("{omission} appears in a string form"));
                }
            }
            None
        }
        "messageNotContains" => {
            let message = actual.get("message").and_then(Value::as_str).unwrap_or("");
            for text in wanted
                .as_array()
                .into_iter()
                .flatten()
                .filter_map(Value::as_str)
            {
                if message.contains(text) {
                    return Some(format!("message contains {text:?}"));
                }
            }
            None
        }
        "exactlyOnce" => {
            let headers = actual.get("headers").and_then(Value::as_array)?;
            for name in wanted
                .as_array()
                .into_iter()
                .flatten()
                .filter_map(Value::as_str)
            {
                let count = headers
                    .iter()
                    .filter(|pair| {
                        pair.get(0)
                            .and_then(Value::as_str)
                            .is_some_and(|header| header.eq_ignore_ascii_case(name))
                    })
                    .count();
                if count != 1 {
                    return Some(format!("{name} was sent {count} times"));
                }
            }
            None
        }
        "uuid4" => {
            let name = wanted.as_str()?;
            let headers = actual.get("headers").and_then(Value::as_array)?;
            let value = headers.iter().find_map(|pair| {
                pair.get(0)
                    .and_then(Value::as_str)
                    .filter(|header| header.eq_ignore_ascii_case(name))
                    .and_then(|_| pair.get(1).and_then(Value::as_str))
            });
            match value {
                Some(value) if is_uuid4(value) => None,
                _ => Some(format!("{name} is not a UUID v4")),
            }
        }
        "replayed" => {
            let observed = actual
                .get("meta")
                .and_then(|meta| meta.get("replayed"))
                .cloned()
                .unwrap_or(Value::Null);
            (observed != *wanted).then(|| format!("replayed {observed} != {wanted}"))
        }
        "requestIds" => {
            let observed = actual.get("requestIds").cloned().unwrap_or(Value::Null);
            (observed != *wanted).then(|| format!("requestIds {observed} != {wanted}"))
        }
        "hasCause" => {
            let has = actual.get("cause").is_some_and(|cause| !cause.is_null());
            (wanted.as_bool() != Some(has)).then(|| format!("hasCause {has}"))
        }
        "serialisedKeeps" => {
            let Some(serialised) = actual.get("serialised").and_then(Value::as_object) else {
                return wanted.as_array().is_none().then_some(String::new());
            };
            for name in wanted
                .as_array()
                .into_iter()
                .flatten()
                .filter_map(Value::as_str)
            {
                if serialised.get(name).is_none_or(Value::is_null) {
                    return Some(format!("serialised lost {name}"));
                }
            }
            None
        }
        "serialisedDrops" => {
            let Some(serialised) = actual.get("serialised").and_then(Value::as_object) else {
                return wanted.as_array().is_none().then_some(String::new());
            };
            for name in wanted
                .as_array()
                .into_iter()
                .flatten()
                .filter_map(Value::as_str)
            {
                if serialised.get(name).is_some_and(|value| !value.is_null()) {
                    return Some(format!("serialised keeps {name}"));
                }
            }
            None
        }
        "searchInputsOmit" => {
            let serialised = actual
                .get("searchInputs")
                .map(Value::to_string)
                .unwrap_or_default();
            for omission in wanted
                .as_array()
                .into_iter()
                .flatten()
                .filter_map(Value::as_str)
            {
                if serialised.contains(omission) {
                    return Some(format!("searchInputs holds {omission}"));
                }
            }
            None
        }
        "match" => {
            let value = actual.get("value").cloned().unwrap_or(Value::Null);
            if matches(Some(&value), wanted) {
                None
            } else {
                Some(format!("value {value} != {wanted}"))
            }
        }
        _ => Some(format!("unknown expectation key {key}")),
    }
}
