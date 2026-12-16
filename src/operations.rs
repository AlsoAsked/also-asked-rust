//! The four flat operations that don't involve waiting on a search.

use std::sync::Arc;

use serde_json::Value;

use crate::Error;
use crate::client::Inner;
use crate::decode::{decode_account_value, decode_page_value, decode_search_value, parse_success};
use crate::engine::Engine;
use crate::exchange::{Outcome, RequestSpec};
use crate::failures::FailureBuilder;
use crate::json::DecodeError;
use crate::models::{Account, ResponseMeta, Search, SearchPage};

/// Validates a search ID before it reaches the URL path.
pub(crate) fn validate_search_id(search_id: &str) -> Result<(), Error> {
    if search_id.is_empty() || !search_id.bytes().all(|byte| byte.is_ascii_alphanumeric()) {
        return Err(Error::invalid_argument(
            "search_id",
            "search_id must be a non-empty run of ASCII letters and digits.",
        ));
    }
    Ok(())
}

fn engine(inner: &Inner) -> Engine<'_> {
    Engine {
        config: &inner.config,
        transport: &inner.transport,
        seams: &inner.seams,
    }
}

fn base_spec(inner: &Inner, method: &'static str, path: String) -> RequestSpec {
    RequestSpec {
        method,
        path,
        query: String::new(),
        payload: None,
        idempotency_key: None,
        max_retries: inner.config.max_retries,
        max_retry_wait: inner.config.max_retry_wait,
        bounds: crate::exchange::CallBounds::none(),
        first_attempt_unbounded: false,
        search: None,
        delete_search_id: None,
    }
}

fn decode_or_unexpected<T>(
    inner: &Inner,
    outcome: &Outcome,
    decode: impl FnOnce(&Value) -> Result<T, DecodeError>,
) -> Result<T, Error> {
    let builder = FailureBuilder {
        secret: &inner.config.api_key,
    };
    if let Some(encoding) = outcome.reply.undecoded_encoding() {
        let error = DecodeError::new(format!(
            "the body has a Content-Encoding the stack did not decode: {encoding}"
        ));
        return Err(builder.unexpected(
            &outcome.exchange,
            &outcome.reply,
            Some(Box::new(error)),
            None,
            outcome.exchange.identity(),
        ));
    }
    let decoded = parse_success(&outcome.reply.body).and_then(|wire| decode(&wire));
    match decoded {
        Ok(value) => Ok(value),
        Err(error) => Err(builder.unexpected(
            &outcome.exchange,
            &outcome.reply,
            Some(Box::new(error)),
            None,
            outcome.exchange.identity(),
        )),
    }
}

pub(crate) async fn get_account(inner: &Arc<Inner>) -> Result<Account, Error> {
    let outcome = engine(inner)
        .request(base_spec(inner, "GET", "/account".to_owned()))
        .await?;
    let meta = outcome.meta.clone();
    decode_or_unexpected(inner, &outcome, |wire| decode_account_value(wire, meta))
}

pub(crate) async fn list_page(
    inner: &Arc<Inner>,
    page: Option<i64>,
    count: Option<i64>,
) -> Result<SearchPage, Error> {
    let mut query = Vec::new();
    if let Some(page) = page {
        query.push(format!("page={page}"));
    }
    if let Some(count) = count {
        query.push(format!("count={count}"));
    }
    let mut spec = base_spec(inner, "GET", "/search".to_owned());
    spec.query = query.join("&");
    let outcome = engine(inner).request(spec).await?;
    let meta = outcome.meta.clone();
    decode_or_unexpected(inner, &outcome, |wire| decode_page_value(wire, meta))
}

pub(crate) async fn get_search(inner: &Arc<Inner>, search_id: &str) -> Result<Search, Error> {
    validate_search_id(search_id)?;
    let outcome = engine(inner)
        .request(base_spec(inner, "GET", format!("/search/{search_id}")))
        .await?;
    let meta = outcome.meta.clone();
    decode_or_unexpected(inner, &outcome, |wire| {
        decode_search_value(wire, Some(meta))
    })
}

pub(crate) async fn delete_search(
    inner: &Arc<Inner>,
    search_id: &str,
) -> Result<ResponseMeta, Error> {
    validate_search_id(search_id)?;
    let mut spec = base_spec(inner, "DELETE", format!("/search/{search_id}"));
    spec.delete_search_id = Some(search_id.to_owned());
    let outcome = engine(inner).request(spec).await?;
    Ok(outcome.meta)
}
