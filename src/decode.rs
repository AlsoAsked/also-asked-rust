//! Decoding the API's JSON into the public models, following the contract's lenient rules.

use jiff::Timestamp;
use serde::Deserialize;
use serde_json::{Map, Value};

use crate::json::{
    DecodeError, as_boolean, as_finite_number, as_int32, as_int64, as_list, as_optional_text,
    as_text, list_int32, list_text, parse_json,
};
use crate::models::{
    Account, Coordinates, FieldError, Query, ResponseMeta, Search, SearchPage, SearchResult,
    SearchSummary, WebhookEvent,
};
use crate::time::parse_rfc3339;
use crate::{
    Environment, Language, QueryStatus, Region, SearchStatus, WebhookEventType, WebhookFormat,
};

/// The decoded JSON value of a successful response.
pub(crate) fn parse_success(body: &[u8]) -> Result<Value, DecodeError> {
    parse_json(body)
}

/// Requires a JSON object.
fn require_object(value: &Value) -> Result<&Map<String, Value>, DecodeError> {
    value
        .as_object()
        .ok_or_else(|| DecodeError::new("body is not a JSON object"))
}

/// The id of a model object: a string, or a decode failure.
fn require_id<'a>(object: &'a Map<String, Value>, what: &str) -> Result<&'a str, DecodeError> {
    object
        .get("id")
        .and_then(Value::as_str)
        .ok_or_else(|| DecodeError::new(format!("response has no {what} id")))
}

fn decode_coordinates(object: &Map<String, Value>) -> Option<Coordinates> {
    let latitude = as_finite_number(object.get("latitude"))?;
    let longitude = as_finite_number(object.get("longitude"))?;
    Some(Coordinates {
        latitude,
        longitude,
    })
}

fn decode_result(value: &Value) -> SearchResult {
    let Some(object) = value.as_object() else {
        return SearchResult {
            question: String::new(),
            position: Vec::new(),
            answer_excerpt: None,
            answer_href: None,
            answer_page_title: None,
            ai_overview: false,
            ai_overview_hrefs: Vec::new(),
            ai_overview_page_titles: Vec::new(),
            results: Vec::new(),
        };
    };
    SearchResult {
        question: as_text(object.get("question")),
        position: as_list(object.get("position"))
            .iter()
            .map(list_int32)
            .collect(),
        answer_excerpt: as_optional_text(object.get("answer_excerpt")),
        answer_href: as_optional_text(object.get("answer_href")),
        answer_page_title: as_optional_text(object.get("answer_page_title")),
        ai_overview: as_boolean(object.get("ai_overview")) == Some(true),
        ai_overview_hrefs: as_list(object.get("ai_overview_hrefs"))
            .iter()
            .map(list_text)
            .collect(),
        ai_overview_page_titles: as_list(object.get("ai_overview_page_titles"))
            .iter()
            .map(list_text)
            .collect(),
        results: as_list(object.get("results"))
            .iter()
            .map(decode_result)
            .collect(),
    }
}

fn decode_query(value: &Value) -> Query {
    let Some(object) = value.as_object() else {
        return Query {
            term: String::new(),
            status: QueryStatus::from(""),
            language_fallback: None,
            region_fallback: None,
            results: Vec::new(),
        };
    };
    Query {
        term: as_text(object.get("term")),
        status: QueryStatus::from(as_text(object.get("status")).as_str()),
        language_fallback: as_boolean(object.get("language_fallback")),
        region_fallback: as_boolean(object.get("region_fallback")),
        results: as_list(object.get("results"))
            .iter()
            .map(decode_result)
            .collect(),
    }
}

/// The fields shared by `Search` and `SearchSummary`.
struct SearchBase {
    id: String,
    language: Option<Language>,
    region: Option<Region>,
    coordinates: Option<Coordinates>,
    status: Option<SearchStatus>,
    deleted: bool,
    depth: Option<i32>,
    cached: Option<bool>,
    created_at: Timestamp,
    updated_at: Timestamp,
    cached_at: Option<Timestamp>,
}

fn decode_search_base(object: &Map<String, Value>) -> Result<SearchBase, DecodeError> {
    let id = require_id(object, "search")?.to_owned();
    Ok(SearchBase {
        id,
        language: as_optional_text(object.get("language"))
            .map(|text| Language::from(text.as_str())),
        region: as_optional_text(object.get("region")).map(|text| Region::from(text.as_str())),
        coordinates: decode_coordinates(object),
        status: as_optional_text(object.get("status"))
            .map(|text| SearchStatus::from(text.as_str())),
        deleted: as_boolean(object.get("deleted")) == Some(true),
        depth: as_int32(object.get("depth")),
        cached: as_boolean(object.get("cached")),
        created_at: as_optional_text(object.get("created_at"))
            .and_then(|text| parse_rfc3339(&text))
            .unwrap_or(Timestamp::UNIX_EPOCH),
        updated_at: as_optional_text(object.get("updated_at"))
            .and_then(|text| parse_rfc3339(&text))
            .unwrap_or(Timestamp::UNIX_EPOCH),
        cached_at: as_optional_text(object.get("cached_at")).and_then(|text| parse_rfc3339(&text)),
    })
}

/// Decodes a search from a JSON value.
pub(crate) fn decode_search_value(
    wire: &Value,
    meta: Option<ResponseMeta>,
) -> Result<Search, DecodeError> {
    let object = require_object(wire)?;
    let base = decode_search_base(object)?;
    let queries_present = object.get("queries").is_some_and(|value| !value.is_null());
    Ok(Search {
        id: base.id,
        language: base.language,
        region: base.region,
        coordinates: base.coordinates,
        status: base.status,
        deleted: base.deleted,
        depth: base.depth,
        cached: base.cached,
        created_at: base.created_at,
        updated_at: base.updated_at,
        cached_at: base.cached_at,
        queries: as_list(object.get("queries"))
            .iter()
            .map(decode_query)
            .collect(),
        meta,
        queries_present,
    })
}

fn decode_summary(value: &Value) -> Result<SearchSummary, DecodeError> {
    let object = value
        .as_object()
        .ok_or_else(|| DecodeError::new("search summary isn't an object"))?;
    let base = decode_search_base(object)?;
    Ok(SearchSummary {
        id: base.id,
        language: base.language,
        region: base.region,
        coordinates: base.coordinates,
        status: base.status,
        deleted: base.deleted,
        depth: base.depth,
        cached: base.cached,
        created_at: base.created_at,
        updated_at: base.updated_at,
        cached_at: base.cached_at,
        terms: as_list(object.get("terms")).iter().map(list_text).collect(),
    })
}

/// Decodes the account from a JSON value.
pub(crate) fn decode_account_value(
    wire: &Value,
    meta: ResponseMeta,
) -> Result<Account, DecodeError> {
    let object = require_object(wire)?;
    let id = require_id(object, "account")?.to_owned();
    Ok(Account {
        id,
        name: as_text(object.get("name")),
        email: as_text(object.get("email")),
        plan_type: crate::PlanType::from(as_text(object.get("plan_type")).as_str()),
        credits: as_int64(object.get("credits")).unwrap_or(0),
        plan_credits: as_int64(object.get("web_credits")).unwrap_or(0),
        pay_as_you_go_credits: as_int64(object.get("api_credits")).unwrap_or(0),
        credits_reset_at: as_optional_text(object.get("credits_reset_at"))
            .and_then(|text| parse_rfc3339(&text))
            .unwrap_or(Timestamp::UNIX_EPOCH),
        registered_at: as_optional_text(object.get("registered_at"))
            .and_then(|text| parse_rfc3339(&text))
            .unwrap_or(Timestamp::UNIX_EPOCH),
        meta,
    })
}

/// Decodes one page of the history from a JSON value.
pub(crate) fn decode_page_value(
    wire: &Value,
    meta: ResponseMeta,
) -> Result<SearchPage, DecodeError> {
    let object = require_object(wire)?;
    let results = as_list(object.get("results"))
        .iter()
        .map(decode_summary)
        .collect::<Result<Vec<_>, _>>()?;
    Ok(SearchPage {
        results,
        total: as_int64(object.get("total")).unwrap_or(0),
        page: as_int64(object.get("page")).unwrap_or(0),
        meta,
    })
}

/// Decodes a validation error's `errors` array.
pub(crate) fn decode_field_errors(value: Option<&Value>) -> Vec<FieldError> {
    as_list(value)
        .iter()
        .map(|item| {
            let object = item.as_object();
            let field = object.and_then(|object| as_optional_text(object.get("field")));
            let message = object.map_or_else(String::new, |object| as_text(object.get("message")));
            FieldError { field, message }
        })
        .collect()
}

/// The `status` of an error body when it's a string, plus the object when it's one.
pub(crate) struct TypedBody {
    pub error_type: Option<String>,
    pub object: Option<Map<String, Value>>,
}

/// Reads an error body leniently: anything that isn't JSON or isn't an object is untyped.
pub(crate) fn typed_body(body: &[u8]) -> TypedBody {
    match parse_json(body) {
        Ok(Value::Object(object)) => {
            let error_type = object
                .get("status")
                .and_then(Value::as_str)
                .map(str::to_owned);
            TypedBody {
                error_type,
                object: Some(object),
            }
        }
        _ => TypedBody {
            error_type: None,
            object: None,
        },
    }
}

/// Canonical JSON text for comparing subtrees: object keys sorted, no whitespace.
fn canonical(value: &Value) -> String {
    match value {
        Value::Object(object) => {
            let mut entries: Vec<(&String, &Value)> = object.iter().collect();
            entries.sort_by_key(|(key, _)| *key);
            let mut text = String::from("{");
            for (index, (key, item)) in entries.iter().enumerate() {
                if index > 0 {
                    text.push(',');
                }
                text.push_str(&serde_json::to_string(key).unwrap_or_default());
                text.push(':');
                text.push_str(&canonical(item));
            }
            text.push('}');
            text
        }
        Value::Array(items) => {
            let mut text = String::from("[");
            for (index, item) in items.iter().enumerate() {
                if index > 0 {
                    text.push(',');
                }
                text.push_str(&canonical(item));
            }
            text.push(']');
            text
        }
        other => serde_json::to_string(other).unwrap_or_default(),
    }
}

fn child_objects(result: &Map<String, Value>) -> Vec<Map<String, Value>> {
    as_list(result.get("results"))
        .iter()
        .filter_map(Value::as_object)
        .cloned()
        .collect()
}

fn descendant_objects(result: &Map<String, Value>) -> Vec<Map<String, Value>> {
    let mut out = Vec::new();
    for child in child_objects(result) {
        let descendants = descendant_objects(&child);
        out.push(child);
        out.extend(descendants);
    }
    out
}

fn subtree_size(result: &Map<String, Value>) -> usize {
    1 + child_objects(result)
        .iter()
        .map(subtree_size)
        .sum::<usize>()
}

fn with_positions(results: &[Map<String, Value>], parent: &[i64], out: &mut Vec<Value>) {
    for (index, result) in results.iter().enumerate() {
        let mut position: Vec<i64> = parent.to_vec();
        position.push(i64::try_from(index + 1).unwrap_or(i64::MAX));
        let mut copy = result.clone();
        copy.insert(
            "position".to_owned(),
            Value::Array(position.iter().map(|part| Value::from(*part)).collect()),
        );
        let children = child_objects(result);
        let mut rebuilt = Vec::new();
        with_positions(&children, &position, &mut rebuilt);
        copy.insert("results".to_owned(), Value::Array(rebuilt));
        out.push(Value::Object(copy));
    }
}

/// Checks that every results item is an object and all child lists are lists; returns clones.
fn checked_results(
    value: Option<&Value>,
    where_: &str,
) -> Result<Vec<Map<String, Value>>, DecodeError> {
    let Some(value) = value else {
        return Ok(Vec::new());
    };
    if value.is_null() {
        return Ok(Vec::new());
    }
    let Value::Array(items) = value else {
        return Err(DecodeError::new(format!("{where_} is not a list")));
    };
    let mut out = Vec::with_capacity(items.len());
    for (index, item) in items.iter().enumerate() {
        let Some(object) = item.as_object() else {
            return Err(DecodeError::new(format!(
                "{where_}[{index}] is not an object"
            )));
        };
        checked_results(object.get("results"), &format!("{where_}[{index}].results"))?;
        out.push(object.clone());
    }
    Ok(out)
}

/// Keeps the real top-level results of a v1 body by multiset subtraction.
fn v1_roots(results: &[Map<String, Value>]) -> Vec<Value> {
    let mut order: Vec<(usize, usize, String)> = results
        .iter()
        .enumerate()
        .map(|(index, result)| {
            (
                index,
                subtree_size(result),
                canonical(&Value::Object(result.clone())),
            )
        })
        .collect();
    order.sort_by(|a, b| b.1.cmp(&a.1).then_with(|| b.0.cmp(&a.0)));
    let mut owed: std::collections::HashMap<String, usize> = std::collections::HashMap::new();
    let mut copies: std::collections::HashSet<usize> = std::collections::HashSet::new();
    for (index, _size, key) in &order {
        if let Some(debt) = owed.get_mut(key)
            && *debt > 0
        {
            *debt -= 1;
            copies.insert(*index);
            continue;
        }
        let result = results.get(*index).cloned().unwrap_or_default();
        for descendant in descendant_objects(&result) {
            let descendant_key = canonical(&Value::Object(descendant));
            *owed.entry(descendant_key).or_insert(0) += 1;
        }
    }
    let kept: Vec<Map<String, Value>> = results
        .iter()
        .enumerate()
        .filter(|(index, _)| !copies.contains(index))
        .map(|(_, result)| result.clone())
        .collect();
    let mut out = Vec::new();
    with_positions(&kept, &[], &mut out);
    out
}

/// Rewrites a v1 webhook body into the v1.1 shape the decoder reads.
fn normalise_v1(mut body: Map<String, Value>) -> Result<Map<String, Value>, DecodeError> {
    let queries_value = body.get("queries").cloned();
    if let Some(value) = queries_value.as_ref()
        && !value.is_null()
        && !value.is_array()
    {
        return Err(DecodeError::new("queries is not a list"));
    }
    let queries = queries_value
        .as_ref()
        .and_then(Value::as_array)
        .cloned()
        .unwrap_or_default();
    let mut normalised = Vec::with_capacity(queries.len());
    for (index, query) in queries.iter().enumerate() {
        let Some(object) = query.as_object() else {
            return Err(DecodeError::new(format!(
                "queries[{index}] is not an object"
            )));
        };
        let checked = checked_results(object.get("results"), &format!("queries[{index}].results"))?;
        let roots = v1_roots(&checked);
        let mut copy = object.clone();
        copy.insert(
            "status".to_owned(),
            if roots.is_empty() {
                Value::Null
            } else {
                Value::String("success".to_owned())
            },
        );
        copy.insert("results".to_owned(), Value::Array(roots));
        normalised.push(Value::Object(copy));
    }
    let decoded_queries = if body.get("status").and_then(Value::as_str) == Some("success") {
        Value::Array(normalised)
    } else if queries_value.is_none_or(|value| value.is_null()) {
        Value::Null
    } else {
        Value::Array(Vec::new())
    };
    body.insert("queries".to_owned(), decoded_queries);
    Ok(body)
}

/// Decodes an authentic webhook body into its event envelope.
pub(crate) fn decode_webhook(raw: &[u8]) -> Result<WebhookEvent, DecodeError> {
    let value = parse_json(raw)?;
    let Value::Object(mut body) = value else {
        return Err(DecodeError::new("webhook body is not a JSON object"));
    };
    for name in ["event_id", "id"] {
        if let Some(value) = body.get(name)
            && !value.is_string()
        {
            return Err(DecodeError::new(format!("{name} is not a string")));
        }
    }
    let is_v1 = !body.contains_key("event_id");
    if is_v1 {
        body = normalise_v1(body)?;
    }
    let event_id = if is_v1 {
        None
    } else {
        as_optional_text(body.get("event_id"))
    };
    let event_type = if is_v1 {
        None
    } else {
        as_optional_text(body.get("event_type")).map(|text| WebhookEventType::from(text.as_str()))
    };
    let environment = if is_v1 {
        None
    } else {
        as_optional_text(body.get("environment")).map(|text| Environment::from(text.as_str()))
    };
    let search = decode_search_value(&Value::Object(body), None)?;
    Ok(WebhookEvent {
        event_id,
        format: if is_v1 {
            WebhookFormat::V1
        } else {
            WebhookFormat::V1_1
        },
        event_type,
        environment,
        search,
    })
}

impl<'de> Deserialize<'de> for Search {
    fn deserialize<D: serde::Deserializer<'de>>(deserializer: D) -> Result<Self, D::Error> {
        let value = Value::deserialize(deserializer)?;
        decode_search_value(&value, None).map_err(serde::de::Error::custom)
    }
}

impl<'de> Deserialize<'de> for SearchSummary {
    fn deserialize<D: serde::Deserializer<'de>>(deserializer: D) -> Result<Self, D::Error> {
        let value = Value::deserialize(deserializer)?;
        decode_summary(&value).map_err(serde::de::Error::custom)
    }
}

impl<'de> Deserialize<'de> for SearchPage {
    fn deserialize<D: serde::Deserializer<'de>>(deserializer: D) -> Result<Self, D::Error> {
        let value = Value::deserialize(deserializer)?;
        decode_page_value(&value, ResponseMeta::default()).map_err(serde::de::Error::custom)
    }
}

impl<'de> Deserialize<'de> for Account {
    fn deserialize<D: serde::Deserializer<'de>>(deserializer: D) -> Result<Self, D::Error> {
        let value = Value::deserialize(deserializer)?;
        decode_account_value(&value, ResponseMeta::default()).map_err(serde::de::Error::custom)
    }
}

impl<'de> Deserialize<'de> for WebhookEvent {
    fn deserialize<D: serde::Deserializer<'de>>(deserializer: D) -> Result<Self, D::Error> {
        let value = Value::deserialize(deserializer)?;
        let bytes = serde_json::to_vec(&value).map_err(serde::de::Error::custom)?;
        decode_webhook(&bytes).map_err(serde::de::Error::custom)
    }
}
