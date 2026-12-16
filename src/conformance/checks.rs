//! Checking a step's outcome against a scenario's expectation.

use std::collections::HashMap;

use serde_json::Value;

use crate::Error;
use crate::conformance::corpus::Contract;
use crate::conformance::normalise::{error as normalise_error, matches, missing};
use crate::conformance::state::{StepOutcome, StepSuccess};

const ERROR_KEYS: &[&str] = &[
    "class",
    "type",
    "statusCode",
    "retryable",
    "reason",
    "requestId",
    "rayId",
    "requestIds",
    "rayIds",
    "attempts",
    "fieldErrors",
    "searchId",
    "page",
    "idempotencyKey",
    "retryBefore",
    "firstSentAt",
    "retryAfter",
    "rateLimit",
    "credits",
    "contentType",
    "bodyExcerpt",
    "bodyExcerptLength",
    "location",
    "argument",
    "fields",
    "present",
    "absent",
    "messageContains",
    "messageNotContains",
    "secretsAbsent",
    "hasCause",
    "serialisedKeeps",
    "serialisedDrops",
    "searchInputsOmit",
];

const META_KEYS: &[&str] = &[
    "requestId",
    "rayId",
    "credits",
    "rateLimit",
    "idempotencyKey",
    "replayed",
    "present",
    "absent",
];

const META_FIELDS: &[&str] = &[
    "requestId",
    "rayId",
    "credits",
    "rateLimit",
    "retryAfter",
    "idempotencyKey",
];

fn step_prefix(step_id: &str) -> String {
    if step_id.is_empty() {
        String::new()
    } else {
        format!("{step_id}: ")
    }
}

fn leaked_secret(forms: &[String], secrets: &[String]) -> Option<String> {
    for secret in secrets {
        if secret.trim().is_empty() {
            continue;
        }
        let candidates = [secret.clone(), secret.trim().to_owned()];
        for candidate in candidates {
            if !candidate.is_empty() && forms.iter().any(|form| form.contains(&candidate)) {
                return Some(candidate);
            }
        }
    }
    None
}

fn error_forms(error: &Error) -> Vec<String> {
    let mut forms = vec![format!("{error}"), format!("{error:?}")];
    let mut source: Option<&(dyn std::error::Error + 'static)> = std::error::Error::source(error);
    let mut depth = 0;
    while let Some(cause) = source {
        forms.push(format!("{cause}"));
        forms.push(format!("{cause:?}"));
        source = cause.source();
        depth += 1;
        if depth > 8 {
            break;
        }
    }
    forms
}

fn repeated_sentences(message: &str) -> Vec<String> {
    let mut sentences: Vec<String> = Vec::new();
    let mut current = String::new();
    let chars: Vec<char> = message.chars().collect();
    let mut index = 0;
    while index < chars.len() {
        let character = chars.get(index).copied().unwrap_or(' ');
        current.push(character);
        let ends_sentence = matches!(character, '.' | '!' | '?')
            && chars.get(index + 1).is_none_or(|next| next.is_whitespace());
        if ends_sentence {
            let trimmed = current.trim().to_owned();
            if !trimmed.is_empty() {
                sentences.push(trimmed);
            }
            current.clear();
            while chars
                .get(index + 1)
                .is_some_and(|next| next.is_whitespace())
            {
                index += 1;
            }
        }
        index += 1;
    }
    let trimmed = current.trim().to_owned();
    if !trimmed.is_empty() {
        sentences.push(trimmed);
    }
    let mut repeated = Vec::new();
    for sentence in &sentences {
        if sentences.iter().filter(|item| *item == sentence).count() > 1
            && !repeated.contains(sentence)
        {
            repeated.push(format!("message repeats {sentence:?}"));
        }
    }
    repeated
}

fn fill_values(error: Option<&Error>, base: &HashMap<String, String>) -> HashMap<String, String> {
    let mut values = base.clone();
    if let Some(error) = error {
        if let Some(key) = error.idempotency_key() {
            values.insert("idempotencyKey".to_owned(), key.as_str().to_owned());
        }
        if let Some(search_id) = error.search_id() {
            values.insert("searchId".to_owned(), search_id.to_owned());
        }
    }
    values
}

/// Checks the error a step must have raised.
#[expect(
    clippy::too_many_lines,
    reason = "one function checks every error expectation key in the same order"
)]
pub(crate) fn check_error(
    step_id: &str,
    error: &Error,
    want: &Value,
    base_values: &HashMap<String, String>,
    secrets: &[String],
    contract: &Contract,
) -> Vec<String> {
    let prefix = step_prefix(step_id);
    let mut failures = Vec::new();
    let Some(want_object) = want.as_object() else {
        return vec![format!("{prefix}error expectation isn't an object")];
    };
    for key in want_object.keys() {
        if !ERROR_KEYS.contains(&key.as_str()) {
            failures.push(format!("{prefix}unknown error expectation key {key}"));
        }
    }
    let dump = normalise_error(error);
    let want_class = want_object
        .get("class")
        .and_then(Value::as_str)
        .unwrap_or("");
    let actual_class = dump.get("class").and_then(Value::as_str).unwrap_or("");
    if actual_class != want_class {
        failures.push(format!(
            "{prefix}expected error {want_class}, got {actual_class}"
        ));
    }
    for (key, expected) in want_object {
        if matches!(
            key.as_str(),
            "class"
                | "messageContains"
                | "messageNotContains"
                | "present"
                | "absent"
                | "fields"
                | "secretsAbsent"
                | "bodyExcerptLength"
                | "argument"
                | "hasCause"
                | "serialisedKeeps"
                | "serialisedDrops"
                | "searchInputsOmit"
        ) {
            continue;
        }
        if !ERROR_KEYS.contains(&key.as_str()) {
            continue;
        }
        let actual = dump.get(key);
        if !matches(actual, expected) {
            failures.push(format!(
                "{prefix}{key} {} != {}",
                actual.map_or_else(|| "null".to_owned(), Value::to_string),
                expected
            ));
        }
    }
    if let Some(length) = want_object.get("bodyExcerptLength").and_then(Value::as_u64) {
        let actual = dump
            .get("bodyExcerpt")
            .and_then(Value::as_str)
            .map_or(0, |text| text.chars().count());
        if u64::try_from(actual).ok() != Some(length) {
            failures.push(format!("{prefix}bodyExcerptLength {actual} != {length}"));
        }
    }
    if let Some(wanted) = want_object.get("argument") {
        let actual = dump.get("argument").cloned().unwrap_or(Value::Null);
        let values = fill_values(Some(error), base_values);
        let ok = match wanted {
            Value::String(text) => {
                let filled = contract.fill(text, &values);
                actual.as_str() == Some(filled.as_str())
            }
            Value::Object(object) => {
                object
                    .get("pattern")
                    .and_then(Value::as_str)
                    .is_some_and(|pattern| {
                        regex::Regex::new(pattern)
                            .is_ok_and(|regex| regex.is_match(actual.as_str().unwrap_or("")))
                    })
            }
            _ => matches(Some(&actual), wanted),
        };
        if !ok {
            failures.push(format!("{prefix}argument {actual} != {wanted}"));
        }
    }
    if let Some(fields) = want_object.get("fields").and_then(Value::as_object) {
        for (name, expected) in fields {
            let actual = dump.get(name);
            if !matches(actual, expected) {
                failures.push(format!(
                    "{prefix}{name} {} != {expected}",
                    actual.map_or_else(|| "null".to_owned(), Value::to_string)
                ));
            }
        }
    }
    let observed_has_cause = std::error::Error::source(error).is_some();
    if let Some(expected) = want_object.get("hasCause")
        && expected.as_bool() != Some(observed_has_cause)
    {
        failures.push(format!(
            "{prefix}hasCause {observed_has_cause} != {expected}"
        ));
    }
    if let Some(omissions) = want_object
        .get("searchInputsOmit")
        .and_then(Value::as_array)
    {
        let serialised = dump
            .get("searchInputs")
            .map(Value::to_string)
            .unwrap_or_default();
        for omission in omissions.iter().filter_map(Value::as_str) {
            if serialised.contains(omission) {
                failures.push(format!(
                    "{prefix}searchInputsOmit: searchInputs holds {omission}"
                ));
            }
        }
    }
    for name in want_object
        .get("present")
        .and_then(Value::as_array)
        .cloned()
        .unwrap_or_default()
    {
        if let Some(name) = name.as_str()
            && dump.get(name).is_none_or(Value::is_null)
        {
            failures.push(format!("{prefix}present {name} missing"));
        }
    }
    for name in want_object
        .get("absent")
        .and_then(Value::as_array)
        .cloned()
        .unwrap_or_default()
    {
        if let Some(name) = name.as_str()
            && dump.get(name).is_some_and(|value| !value.is_null())
        {
            failures.push(format!("{prefix}absent {name} present"));
        }
    }
    let message = dump
        .get("message")
        .and_then(Value::as_str)
        .unwrap_or("")
        .to_owned();
    let values = fill_values(Some(error), base_values);
    for text in want_object
        .get("messageContains")
        .and_then(Value::as_array)
        .cloned()
        .unwrap_or_default()
    {
        if let Some(text) = text.as_str() {
            let filled = contract.fill(text, &values);
            if !message.contains(&filled) {
                failures.push(format!("{prefix}message lacks {filled:?}"));
            }
        }
    }
    for text in want_object
        .get("messageNotContains")
        .and_then(Value::as_array)
        .cloned()
        .unwrap_or_default()
    {
        if let Some(text) = text.as_str() {
            let filled = contract.fill(text, &values);
            if message.contains(&filled) {
                failures.push(format!("{prefix}message contains {filled:?}"));
            }
        }
    }
    for problem in repeated_sentences(&message) {
        failures.push(format!("{prefix}{problem}"));
    }
    if want_object.get("secretsAbsent").and_then(Value::as_bool) == Some(true) {
        let forms = error_forms(error);
        if leaked_secret(&forms, secrets).is_some() {
            failures.push(format!(
                "{prefix}secretsAbsent: a secret appears in the error's forms"
            ));
        }
    }
    // Rust errors have no serialisation, so the serialised keys are not checked here.
    failures
}

/// Checks the response metadata of a value against the expectation.
pub(crate) fn check_meta(step_id: &str, meta: Option<&Value>, want: &Value) -> Vec<String> {
    let step = step_prefix(step_id);
    let Some(want_object) = want.as_object() else {
        return vec![format!("{step}meta expectation isn't an object")];
    };
    let mut failures = Vec::new();
    for key in want_object.keys() {
        if !META_KEYS.contains(&key.as_str()) {
            failures.push(format!("{step}unknown meta expectation key {key}"));
        }
    }
    let Some(meta_object) = meta.and_then(Value::as_object) else {
        return vec![format!("{step}meta missing")];
    };
    for list in ["present", "absent"] {
        for name in want_object
            .get(list)
            .and_then(Value::as_array)
            .cloned()
            .unwrap_or_default()
        {
            if let Some(name) = name.as_str()
                && !META_FIELDS.contains(&name)
            {
                failures.push(format!("{step}meta.{list} names unknown field {name}"));
            }
        }
    }
    for name in want_object
        .get("present")
        .and_then(Value::as_array)
        .cloned()
        .unwrap_or_default()
    {
        if let Some(name) = name.as_str()
            && META_FIELDS.contains(&name)
            && meta_object.get(name).is_none_or(Value::is_null)
        {
            failures.push(format!("{step}meta.{name} missing"));
        }
    }
    for name in want_object
        .get("absent")
        .and_then(Value::as_array)
        .cloned()
        .unwrap_or_default()
    {
        if let Some(name) = name.as_str()
            && META_FIELDS.contains(&name)
        {
            let value = meta_object.get(name);
            let absent = value.is_none_or(Value::is_null)
                || (name == "replayed" && value == Some(&Value::Bool(false)));
            if !absent {
                failures.push(format!("{step}meta.{name} present"));
            }
        }
    }
    for (key, expected) in want_object {
        if key == "present" || key == "absent" || !META_KEYS.contains(&key.as_str()) {
            continue;
        }
        let actual = meta_object.get(key);
        if !matches(actual, expected) {
            failures.push(format!(
                "{step}meta.{key} {} != {expected}",
                actual.map_or_else(|| "null".to_owned(), Value::to_string)
            ));
        }
    }
    failures
}

/// Checks a step's value and its string forms.
pub(crate) fn check_value(
    step_id: &str,
    success: &StepSuccess,
    expected: &Value,
    secrets: &[String],
) -> Vec<String> {
    let step = step_prefix(step_id);
    let Some(expected_object) = expected.as_object() else {
        return vec![format!("{step}value expectation isn't an object")];
    };
    let mut failures = missing(
        Some(&success.value),
        expected_object.get("value").unwrap_or(&Value::Null),
        "value",
    );
    if let Some(names) = expected_object
        .get("stringFormsOmit")
        .and_then(Value::as_array)
    {
        for name in names.iter().filter_map(Value::as_str) {
            let Some(text) = success.value.get(name).and_then(Value::as_str) else {
                continue;
            };
            if !text.is_empty() && success.forms.iter().any(|form| form.contains(text)) {
                failures.push(format!(
                    "{step}stringFormsOmit: {name} appears in a string form"
                ));
            }
        }
    }
    if expected_object
        .get("secretsAbsent")
        .and_then(Value::as_bool)
        == Some(true)
        && leaked_secret(&success.forms, secrets).is_some()
    {
        failures.push(format!(
            "{step}secretsAbsent: a secret appears in the value's forms"
        ));
    }
    failures
}

/// Checks a step's outcome against its expectation.
pub(crate) fn check_outcome(
    step_id: &str,
    outcome: &StepOutcome,
    success: Option<&StepSuccess>,
    expected: &Value,
    secrets: &[String],
    contract: &Contract,
) -> Vec<String> {
    let step = step_prefix(step_id);
    let Some(expected_object) = expected.as_object() else {
        return vec![format!("{step}outcome expectation isn't an object")];
    };
    for key in expected_object.keys() {
        if !matches!(
            key.as_str(),
            "error" | "cancelled" | "value" | "meta" | "stringFormsOmit" | "secretsAbsent"
        ) {
            return vec![format!("{step}unknown expectation key {key}")];
        }
    }
    if let Some(want_error) = expected_object.get("error") {
        return match outcome {
            StepOutcome::Error(error) => check_error(
                step_id,
                error,
                want_error,
                &HashMap::new(),
                secrets,
                contract,
            ),
            StepOutcome::Value(_) | StepOutcome::Cancelled => {
                vec![format!("{step}expected error, got a value")]
            }
        };
    }
    if let Some(cancelled) = expected_object.get("cancelled")
        && cancelled.as_bool() == Some(true)
    {
        return match outcome {
            StepOutcome::Cancelled => Vec::new(),
            _ => vec![format!("{step}expected cancellation, got an outcome")],
        };
    }
    match outcome {
        StepOutcome::Error(error) => {
            return vec![format!(
                "{step}unexpected error {}: {error}",
                normalise_error(error)
                    .get("class")
                    .and_then(Value::as_str)
                    .unwrap_or("Error")
            )];
        }
        StepOutcome::Cancelled => return vec![format!("{step}was cancelled")],
        StepOutcome::Value(_) => {}
    }
    let mut failures = Vec::new();
    let Some(success) = success else {
        return vec![format!("{step}value missing")];
    };
    if let Some(meta_want) = expected_object.get("meta") {
        failures.extend(check_meta(step_id, success.meta.as_ref(), meta_want));
    }
    if expected_object.get("value").is_some()
        || expected_object.get("stringFormsOmit").is_some()
        || expected_object.get("secretsAbsent").is_some()
    {
        let mut forms_expected = serde_json::Map::new();
        if let Some(value) = expected_object.get("value") {
            forms_expected.insert("value".to_owned(), value.clone());
        }
        if let Some(value) = expected_object.get("stringFormsOmit") {
            forms_expected.insert("stringFormsOmit".to_owned(), value.clone());
        }
        if let Some(value) = expected_object.get("secretsAbsent") {
            forms_expected.insert("secretsAbsent".to_owned(), value.clone());
        }
        failures.extend(check_value(
            step_id,
            success,
            &Value::Object(forms_expected),
            secrets,
        ));
    }
    failures
}
