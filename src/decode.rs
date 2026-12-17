//! Decoding the API's JSON into the public models, following the contract's lenient rules.

use crate::json::Map;
use jiff::Timestamp;
use serde_json::Value;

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
fn require_object(value: &Value) -> Result<&Map, DecodeError> {
    value
        .as_object()
        .ok_or_else(|| DecodeError::new("body is not a JSON object"))
}

/// The id of a model object: a string, or a decode failure.
fn require_id<'a>(object: &'a Map, what: &str) -> Result<&'a str, DecodeError> {
    object
        .get("id")
        .and_then(Value::as_str)
        .ok_or_else(|| DecodeError::new(format!("response has no {what} id")))
}

fn decode_coordinates(object: &Map) -> Option<Coordinates> {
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

fn decode_search_base(object: &Map) -> Result<SearchBase, DecodeError> {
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
#[derive(Clone)]
pub(crate) struct TypedBody {
    pub error_type: Option<String>,
    pub object: Option<Map>,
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

/// Decodes an authentic webhook body into its event envelope.
#[cfg(feature = "webhooks")]
pub(crate) fn decode_webhook(raw: &[u8]) -> Result<WebhookEvent, DecodeError> {
    decode_webhook_value(parse_json(raw)?)
}

fn decode_webhook_value(value: Value) -> Result<WebhookEvent, DecodeError> {
    let Value::Object(body) = value else {
        return Err(DecodeError::new("webhook body is not a JSON object"));
    };
    let Some(event_id) = body.get("event_id") else {
        return Err(DecodeError::new(
            "This webhook body was sent for a search created through API v1; this SDK only supports API v1.1 webhooks.",
        ));
    };
    let Some(event_id) = event_id.as_str() else {
        return Err(DecodeError::new("event_id is not a string"));
    };
    let event_id = event_id.to_owned();
    if let Some(id) = body.get("id")
        && !id.is_string()
    {
        return Err(DecodeError::new("id is not a string"));
    }
    let event_type =
        as_optional_text(body.get("event_type")).map(|text| WebhookEventType::from(text.as_str()));
    let environment =
        as_optional_text(body.get("environment")).map(|text| Environment::from(text.as_str()));
    let search = decode_search_value(&Value::Object(body), None)?;
    Ok(WebhookEvent {
        event_id,
        format: WebhookFormat::V1_1,
        event_type,
        environment,
        search,
    })
}

impl TryFrom<Value> for Search {
    type Error = String;

    fn try_from(value: Value) -> Result<Self, Self::Error> {
        decode_search_value(&value, None).map_err(|error| error.to_string())
    }
}

impl TryFrom<Value> for SearchSummary {
    type Error = String;

    fn try_from(value: Value) -> Result<Self, Self::Error> {
        decode_summary(&value).map_err(|error| error.to_string())
    }
}

impl TryFrom<Value> for SearchPage {
    type Error = String;

    fn try_from(value: Value) -> Result<Self, Self::Error> {
        decode_page_value(&value, ResponseMeta::default()).map_err(|error| error.to_string())
    }
}

impl TryFrom<Value> for Account {
    type Error = String;

    fn try_from(value: Value) -> Result<Self, Self::Error> {
        decode_account_value(&value, ResponseMeta::default()).map_err(|error| error.to_string())
    }
}

impl TryFrom<Value> for WebhookEvent {
    type Error = String;

    fn try_from(value: Value) -> Result<Self, Self::Error> {
        decode_webhook_value(value).map_err(|error| error.to_string())
    }
}
