//! The four flat operations that don't involve waiting on a search.

use std::sync::Arc;

use crate::json::JsonValue as Value;

use crate::Error;
use crate::client::Inner;
use crate::decode::{decode_account_value, decode_page_value, decode_search_value, parse_success};
use crate::exchange::{Outcome, Request};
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

/// Decodes a response body and turns a decoding failure into the contract's unexpected-response
/// error. `resend_key` carries the key only for an ambiguous search POST.
pub(crate) fn decode_reply<T>(
    inner: &Inner,
    outcome: &Outcome,
    resend_key: Option<&str>,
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
            resend_key,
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
            resend_key,
            outcome.exchange.identity(),
        )),
    }
}

fn decode_or_unexpected<T>(
    inner: &Inner,
    outcome: &Outcome,
    decode: impl FnOnce(&Value) -> Result<T, DecodeError>,
) -> Result<T, Error> {
    decode_reply(inner, outcome, None, decode)
}

pub(crate) async fn get_account(inner: &Arc<Inner>) -> Result<Account, Error> {
    let outcome = inner.request(Request::get_account(&inner.config)).await?;
    let meta = outcome.meta.clone();
    decode_or_unexpected(inner, &outcome, |wire| decode_account_value(wire, meta))
}

pub(crate) async fn list_page(
    inner: &Arc<Inner>,
    page: Option<i64>,
    count: Option<i64>,
) -> Result<SearchPage, Error> {
    let outcome = inner
        .request(Request::list_searches(&inner.config, page, count))
        .await?;
    let meta = outcome.meta.clone();
    decode_or_unexpected(inner, &outcome, |wire| decode_page_value(wire, meta))
}

pub(crate) async fn get_search(inner: &Arc<Inner>, search_id: &str) -> Result<Search, Error> {
    validate_search_id(search_id)?;
    let outcome = inner
        .request(Request::get_search(&inner.config, search_id))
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
    let outcome = inner
        .request(Request::delete_search(&inner.config, search_id))
        .await?;
    Ok(outcome.meta)
}
