//! Turning the SDK's values into the contract's normalised shape and matching expectations.

use serde_json::{Map, Value};

use crate::models::{
    Account, Coordinates, Query, ResponseMeta, Search, SearchPage, SearchResult, SearchSummary,
    WebhookEvent,
};
use crate::time::format_timestamp_millis;
use crate::{Error, ErrorKind, FieldError, SearchInputs};

/// The JSON value of a number, or null when it isn't finite.
pub(crate) fn number(value: f64) -> Value {
    serde_json::Number::from_f64(value).map_or(Value::Null, Value::Number)
}

/// The normalised form of a response timestamp.
pub(crate) fn time(timestamp: jiff::Timestamp) -> Value {
    Value::String(format_timestamp_millis(timestamp))
}

/// The normalised form of optional text.
fn optional_text(value: Option<&str>) -> Value {
    value.map_or(Value::Null, |text| Value::String(text.to_owned()))
}

/// The normalised form of optional coordinates.
pub(crate) fn coordinates(value: Option<Coordinates>) -> Value {
    match value {
        None => Value::Null,
        Some(value) => {
            let mut object = Map::new();
            object.insert("latitude".to_owned(), number(value.latitude));
            object.insert("longitude".to_owned(), number(value.longitude));
            Value::Object(object)
        }
    }
}

/// The normalised form of response metadata.
pub(crate) fn meta(value: &ResponseMeta) -> Value {
    let mut object = Map::new();
    object.insert(
        "requestId".to_owned(),
        optional_text(value.request_id.as_deref()),
    );
    object.insert("rayId".to_owned(), optional_text(value.ray_id.as_deref()));
    object.insert(
        "credits".to_owned(),
        value.credits.map_or(Value::Null, Value::from),
    );
    object.insert(
        "rateLimit".to_owned(),
        match &value.rate_limit {
            None => Value::Null,
            Some(limit) => {
                let mut object = Map::new();
                object.insert("limit".to_owned(), Value::from(limit.limit));
                object.insert("remaining".to_owned(), Value::from(limit.remaining));
                object.insert("resetAt".to_owned(), time(limit.reset_at));
                Value::Object(object)
            }
        },
    );
    object.insert(
        "idempotencyKey".to_owned(),
        optional_text(
            value
                .idempotency_key
                .as_ref()
                .map(crate::IdempotencyKey::as_str),
        ),
    );
    object.insert("replayed".to_owned(), Value::Bool(value.replayed));
    Value::Object(object)
}

/// The pre-order positions of a list of results, including the roots.
fn positions(results: &[&SearchResult]) -> Value {
    Value::Array(
        results
            .iter()
            .map(|result| {
                Value::Array(
                    result
                        .position
                        .iter()
                        .map(|part| Value::from(*part))
                        .collect(),
                )
            })
            .collect(),
    )
}

fn result(value: &SearchResult) -> Value {
    let mut object = Map::new();
    object.insert("question".to_owned(), Value::String(value.question.clone()));
    object.insert(
        "position".to_owned(),
        Value::Array(
            value
                .position
                .iter()
                .map(|part| Value::from(*part))
                .collect(),
        ),
    );
    object.insert(
        "answerExcerpt".to_owned(),
        optional_text(value.answer_excerpt.as_deref()),
    );
    object.insert(
        "answerHref".to_owned(),
        optional_text(value.answer_href.as_deref()),
    );
    object.insert(
        "answerPageTitle".to_owned(),
        optional_text(value.answer_page_title.as_deref()),
    );
    object.insert("aiOverview".to_owned(), Value::Bool(value.ai_overview));
    object.insert(
        "aiOverviewHrefs".to_owned(),
        Value::Array(
            value
                .ai_overview_hrefs
                .iter()
                .cloned()
                .map(Value::String)
                .collect(),
        ),
    );
    object.insert(
        "aiOverviewPageTitles".to_owned(),
        Value::Array(
            value
                .ai_overview_page_titles
                .iter()
                .cloned()
                .map(Value::String)
                .collect(),
        ),
    );
    object.insert(
        "results".to_owned(),
        Value::Array(value.results.iter().map(result).collect()),
    );
    object.insert(
        "resultsDepthFirst".to_owned(),
        positions(&value.results_depth_first()),
    );
    Value::Object(object)
}

fn query(value: &Query) -> Value {
    let mut object = Map::new();
    object.insert("term".to_owned(), Value::String(value.term.clone()));
    object.insert(
        "status".to_owned(),
        Value::String(value.status.as_str().to_owned()),
    );
    object.insert(
        "languageFallback".to_owned(),
        value.language_fallback.map_or(Value::Null, Value::Bool),
    );
    object.insert(
        "regionFallback".to_owned(),
        value.region_fallback.map_or(Value::Null, Value::Bool),
    );
    object.insert(
        "results".to_owned(),
        Value::Array(value.results.iter().map(result).collect()),
    );
    object.insert("isSuccess".to_owned(), Value::Bool(value.is_success()));
    object.insert(
        "resultsDepthFirst".to_owned(),
        positions(&value.results_depth_first()),
    );
    Value::Object(object)
}

fn search_base(value: &Search) -> Map<String, Value> {
    let mut object = Map::new();
    object.insert("id".to_owned(), Value::String(value.id.clone()));
    object.insert(
        "language".to_owned(),
        optional_text(value.language.as_ref().map(crate::Language::as_str)),
    );
    object.insert(
        "region".to_owned(),
        optional_text(value.region.as_ref().map(crate::Region::as_str)),
    );
    object.insert("coordinates".to_owned(), coordinates(value.coordinates));
    object.insert(
        "status".to_owned(),
        optional_text(value.status.as_ref().map(crate::SearchStatus::as_str)),
    );
    object.insert("deleted".to_owned(), Value::Bool(value.deleted));
    object.insert(
        "depth".to_owned(),
        value.depth.map_or(Value::Null, Value::from),
    );
    object.insert(
        "cached".to_owned(),
        value.cached.map_or(Value::Null, Value::Bool),
    );
    object.insert("createdAt".to_owned(), time(value.created_at));
    object.insert("updatedAt".to_owned(), time(value.updated_at));
    object.insert(
        "cachedAt".to_owned(),
        value.cached_at.map_or(Value::Null, time),
    );
    object
}

/// The normalised form of a search.
pub(crate) fn search(value: &Search) -> Value {
    let mut object = search_base(value);
    object.insert(
        "queries".to_owned(),
        Value::Array(value.queries.iter().map(query).collect()),
    );
    object.insert("isComplete".to_owned(), Value::Bool(value.is_complete()));
    object.insert("isDeleted".to_owned(), Value::Bool(value.is_deleted()));
    object.insert(
        "resultsDepthFirst".to_owned(),
        positions(&value.results_depth_first()),
    );
    Value::Object(object)
}

fn summary(value: &SearchSummary) -> Value {
    let mut object = Map::new();
    object.insert("id".to_owned(), Value::String(value.id.clone()));
    object.insert(
        "language".to_owned(),
        optional_text(value.language.as_ref().map(crate::Language::as_str)),
    );
    object.insert(
        "region".to_owned(),
        optional_text(value.region.as_ref().map(crate::Region::as_str)),
    );
    object.insert("coordinates".to_owned(), coordinates(value.coordinates));
    object.insert(
        "status".to_owned(),
        optional_text(value.status.as_ref().map(crate::SearchStatus::as_str)),
    );
    object.insert("deleted".to_owned(), Value::Bool(value.deleted));
    object.insert(
        "depth".to_owned(),
        value.depth.map_or(Value::Null, Value::from),
    );
    object.insert(
        "cached".to_owned(),
        value.cached.map_or(Value::Null, Value::Bool),
    );
    object.insert("createdAt".to_owned(), time(value.created_at));
    object.insert("updatedAt".to_owned(), time(value.updated_at));
    object.insert(
        "cachedAt".to_owned(),
        value.cached_at.map_or(Value::Null, time),
    );
    object.insert(
        "terms".to_owned(),
        Value::Array(value.terms.iter().cloned().map(Value::String).collect()),
    );
    object.insert("isDeleted".to_owned(), Value::Bool(value.is_deleted()));
    Value::Object(object)
}

/// The normalised form of one history page.
pub(crate) fn page(value: &SearchPage) -> Value {
    let mut object = Map::new();
    object.insert(
        "results".to_owned(),
        Value::Array(value.results.iter().map(summary).collect()),
    );
    object.insert("total".to_owned(), Value::from(value.total));
    object.insert("page".to_owned(), Value::from(value.page));
    Value::Object(object)
}

/// The normalised form of a summary list, for the iterator's value.
pub(crate) fn summaries(values: &[SearchSummary]) -> Value {
    Value::Array(values.iter().map(summary).collect())
}

/// The normalised form of the account.
pub(crate) fn account(value: &Account) -> Value {
    let mut object = Map::new();
    object.insert("id".to_owned(), Value::String(value.id.clone()));
    object.insert("name".to_owned(), Value::String(value.name.clone()));
    object.insert("email".to_owned(), Value::String(value.email.clone()));
    object.insert(
        "planType".to_owned(),
        Value::String(value.plan_type.as_str().to_owned()),
    );
    object.insert("credits".to_owned(), Value::from(value.credits));
    object.insert("planCredits".to_owned(), Value::from(value.plan_credits));
    object.insert(
        "payAsYouGoCredits".to_owned(),
        Value::from(value.pay_as_you_go_credits),
    );
    object.insert("creditsResetAt".to_owned(), time(value.credits_reset_at));
    object.insert("registeredAt".to_owned(), time(value.registered_at));
    Value::Object(object)
}

/// The normalised form of a verified webhook event.
pub(crate) fn event(value: &WebhookEvent) -> Value {
    let mut object = Map::new();
    object.insert(
        "eventId".to_owned(),
        optional_text(value.event_id.as_deref()),
    );
    object.insert(
        "format".to_owned(),
        Value::String(value.format.as_str().to_owned()),
    );
    object.insert(
        "type".to_owned(),
        optional_text(
            value
                .event_type
                .as_ref()
                .map(crate::WebhookEventType::as_str),
        ),
    );
    object.insert(
        "environment".to_owned(),
        optional_text(value.environment.as_ref().map(crate::Environment::as_str)),
    );
    object.insert("search".to_owned(), search(&value.search));
    Value::Object(object)
}

/// The normalised form of the search inputs on an outcome-unknown error.
pub(crate) fn search_inputs(value: &SearchInputs) -> Value {
    let mut object = Map::new();
    object.insert(
        "terms".to_owned(),
        Value::Array(value.terms.iter().cloned().map(Value::String).collect()),
    );
    object.insert(
        "language".to_owned(),
        optional_text(value.language.as_ref().map(crate::Language::as_str)),
    );
    object.insert(
        "region".to_owned(),
        optional_text(value.region.as_ref().map(crate::Region::as_str)),
    );
    object.insert(
        "depth".to_owned(),
        value.depth.map_or(Value::Null, Value::from),
    );
    object.insert(
        "fresh".to_owned(),
        value.fresh.map_or(Value::Null, Value::Bool),
    );
    object.insert(
        "notifyWebhooks".to_owned(),
        value.notify_webhooks.map_or(Value::Null, Value::Bool),
    );
    object.insert("coordinates".to_owned(), coordinates(value.coordinates));
    Value::Object(object)
}

fn field_error(value: &FieldError) -> Value {
    let mut object = Map::new();
    object.insert("field".to_owned(), optional_text(value.field.as_deref()));
    object.insert("message".to_owned(), Value::String(value.message.clone()));
    Value::Object(object)
}

fn class_name(kind: ErrorKind) -> &'static str {
    match kind {
        ErrorKind::Configuration => "ConfigurationError",
        ErrorKind::InvalidArgument => "InvalidArgumentError",
        ErrorKind::Api => "ApiError",
        ErrorKind::Authentication => "AuthenticationError",
        ErrorKind::InsufficientPlan => "InsufficientPlanError",
        ErrorKind::InsufficientCredits => "InsufficientCreditsError",
        ErrorKind::BadRequest => "BadRequestError",
        ErrorKind::NotFound => "NotFoundError",
        ErrorKind::UnknownEndpoint => "UnknownEndpointError",
        ErrorKind::MethodNotAllowed => "MethodNotAllowedError",
        ErrorKind::Validation => "ValidationError",
        ErrorKind::IdempotencyKeyMismatch => "IdempotencyKeyMismatchError",
        ErrorKind::RateLimit => "RateLimitError",
        ErrorKind::Server => "ServerError",
        ErrorKind::UnexpectedResponse => "UnexpectedResponseError",
        ErrorKind::ApiConnection => "ApiConnectionError",
        ErrorKind::ApiTimeout => "ApiTimeoutError",
        ErrorKind::SearchOutcomeUnknown => "SearchOutcomeUnknownError",
        ErrorKind::SearchWaitTimeout => "SearchWaitTimeoutError",
        ErrorKind::SearchDeleted => "SearchDeletedError",
        ErrorKind::WebhookVerification => "WebhookVerificationError",
        ErrorKind::WebhookMalformedBody => "WebhookMalformedBodyError",
        ErrorKind::WebhookBodyTooLarge => "WebhookBodyTooLargeError",
    }
}

/// The normalised form of an error.
#[expect(
    clippy::too_many_lines,
    reason = "every error field is normalised in one place"
)]
pub(crate) fn error(value: &Error) -> Value {
    let mut object = Map::new();
    object.insert(
        "class".to_owned(),
        Value::String(class_name(value.kind()).to_owned()),
    );
    object.insert("message".to_owned(), Value::String(value.to_string()));
    object.insert("retryable".to_owned(), Value::Bool(value.is_retryable()));
    object.insert("requestId".to_owned(), optional_text(value.request_id()));
    object.insert("rayId".to_owned(), optional_text(value.ray_id()));
    object.insert(
        "credits".to_owned(),
        value.credits().map_or(Value::Null, Value::from),
    );
    object.insert(
        "rateLimit".to_owned(),
        match value.rate_limit() {
            None => Value::Null,
            Some(limit) => {
                let mut object = Map::new();
                object.insert("limit".to_owned(), Value::from(limit.limit));
                object.insert("remaining".to_owned(), Value::from(limit.remaining));
                object.insert("resetAt".to_owned(), time(limit.reset_at));
                Value::Object(object)
            }
        },
    );
    object.insert(
        "retryAfter".to_owned(),
        value
            .retry_after()
            .map_or(Value::Null, |duration| number(duration.as_secs_f64())),
    );
    object.insert("searchId".to_owned(), optional_text(value.search_id()));
    object.insert("type".to_owned(), optional_text(value.error_type()));
    object.insert(
        "statusCode".to_owned(),
        value
            .status_code()
            .map_or(Value::Null, |status| Value::from(status.as_u16())),
    );
    object.insert(
        "requestIds".to_owned(),
        Value::Array(
            value
                .request_ids()
                .iter()
                .cloned()
                .map(Value::String)
                .collect(),
        ),
    );
    object.insert(
        "rayIds".to_owned(),
        Value::Array(value.ray_ids().iter().cloned().map(Value::String).collect()),
    );
    object.insert(
        "attempts".to_owned(),
        value.attempts().map_or(Value::Null, Value::from),
    );
    object.insert(
        "idempotencyKey".to_owned(),
        optional_text(value.idempotency_key().map(crate::IdempotencyKey::as_str)),
    );
    object.insert(
        "contentType".to_owned(),
        optional_text(value.content_type()),
    );
    object.insert(
        "bodyExcerpt".to_owned(),
        optional_text(value.body_excerpt()),
    );
    object.insert(
        "fieldErrors".to_owned(),
        Value::Array(value.field_errors().iter().map(field_error).collect()),
    );
    object.insert(
        "page".to_owned(),
        value.page().map_or(Value::Null, Value::from),
    );
    object.insert(
        "searchInputs".to_owned(),
        value.search_inputs().map_or(Value::Null, search_inputs),
    );
    object.insert(
        "firstSentAt".to_owned(),
        value.first_sent_at().map_or(Value::Null, time),
    );
    object.insert(
        "retryBefore".to_owned(),
        value.retry_before().map_or(Value::Null, time),
    );
    object.insert(
        "lastSearch".to_owned(),
        value.last_search().map_or(Value::Null, search),
    );
    object.insert(
        "reason".to_owned(),
        optional_text(value.reason().map(crate::WebhookVerificationReason::as_str)),
    );
    object.insert("allow".to_owned(), optional_text(value.allow()));
    object.insert("location".to_owned(), optional_text(value.location()));
    object.insert(
        "maxBodyBytes".to_owned(),
        value.max_body_bytes().map_or(Value::Null, Value::from),
    );
    object.insert("argument".to_owned(), optional_text(value.argument()));
    Value::Object(object)
}

/// Whether a value matches an expectation, placeholders included.
#[expect(
    clippy::float_cmp,
    reason = "JSON numbers compare by their exact f64 value"
)]
pub(crate) fn matches(actual: Option<&Value>, expected: &Value) -> bool {
    match expected {
        Value::String(text) if text == "$any" => true,
        Value::String(text) if text == "$absent" => actual.is_none_or(Value::is_null),
        Value::String(text) if text == "$uuid4" => {
            actual.and_then(Value::as_str).is_some_and(is_uuid4)
        }
        Value::Object(expected) => {
            let Some(Value::Object(actual)) = actual else {
                return false;
            };
            expected
                .iter()
                .all(|(key, value)| matches(actual.get(key), value))
        }
        Value::Array(expected) => {
            let Some(Value::Array(actual)) = actual else {
                return false;
            };
            actual.len() == expected.len()
                && expected
                    .iter()
                    .enumerate()
                    .all(|(index, value)| matches(actual.get(index), value))
        }
        Value::Number(expected_number) => {
            let Some(Value::Number(actual_number)) = actual else {
                return false;
            };
            actual_number
                .as_f64()
                .zip(expected_number.as_f64())
                .is_some_and(|(left, right)| left == right)
        }
        other => actual == Some(other),
    }
}

/// Whether a string is a lowercase UUID v4.
pub(crate) fn is_uuid4(value: &str) -> bool {
    if value.len() != 36 {
        return false;
    }
    let bytes = value.as_bytes();
    for (index, byte) in bytes.iter().enumerate() {
        let valid = match index {
            8 | 13 | 18 | 23 => *byte == b'-',
            14 => *byte == b'4',
            19 => matches!(byte, b'8' | b'9' | b'a' | b'b'),
            _ => byte.is_ascii_hexdigit() && !byte.is_ascii_uppercase(),
        };
        if !valid {
            return false;
        }
    }
    true
}

/// Lists what an actual value lacks of an expectation.
pub(crate) fn missing(actual: Option<&Value>, expected: &Value, path: &str) -> Vec<String> {
    if matches(actual, expected) {
        return Vec::new();
    }
    let mut out = Vec::new();
    match expected {
        Value::Object(expected_object) => {
            if let Some(Value::Object(actual_object)) = actual {
                for (key, value) in expected_object {
                    let child_path = format!("{path}.{key}");
                    if actual_object.contains_key(key) || matches(None, value) {
                        out.extend(missing(actual_object.get(key), value, &child_path));
                    } else {
                        out.push(format!("{child_path} missing"));
                    }
                }
            } else {
                out.push(format!(
                    "{path}: {} != {}",
                    actual.map_or_else(|| "missing".to_owned(), Value::to_string),
                    expected
                ));
            }
        }
        Value::Array(expected_array) => {
            if let Some(Value::Array(actual_array)) = actual {
                if actual_array.len() != expected_array.len() {
                    out.push(format!(
                        "{path} length {} != {}",
                        actual_array.len(),
                        expected_array.len()
                    ));
                }
                for (index, value) in expected_array.iter().enumerate() {
                    out.extend(missing(
                        actual_array.get(index),
                        value,
                        &format!("{path}[{index}]"),
                    ));
                }
            } else {
                out.push(format!(
                    "{path}: {} != {}",
                    actual.map_or_else(|| "missing".to_owned(), Value::to_string),
                    expected
                ));
            }
        }
        other => out.push(format!(
            "{path}: {} != {}",
            actual.map_or_else(|| "missing".to_owned(), Value::to_string),
            other
        )),
    }
    out
}
