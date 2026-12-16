//! Performing, starting and waiting for searches.

use core::time::Duration;
use std::sync::Arc;
use std::time::Instant;

use crate::client::Inner;
use crate::decode::{decode_search_value, parse_success};
use crate::defaults::{POLL_GAPS, POLL_INTERVAL, START_SEARCH_CONFLICT_BUDGET, WAIT_TIMEOUT};
use crate::engine::Engine;
use crate::exchange::{
    CallBounds, Outcome, RequestSpec, SearchCall, SearchPayload, SearchState, lock_state,
};
use crate::failures::FailureBuilder;
use crate::json::DecodeError;
use crate::models::{ResponseMeta, Search};
use crate::retry::{Bound, bounded_delay};
use crate::{Error, IdempotencyKey, SearchInputs};

fn engine(inner: &Inner) -> Engine<'_> {
    Engine {
        config: &inner.config,
        transport: &inner.transport,
        seams: &inner.seams,
    }
}

fn builder(inner: &Inner) -> FailureBuilder<'_> {
    FailureBuilder {
        secret: &inner.config.api_key,
    }
}

fn deadline_bound(inner: &Inner, deadline: Option<Instant>) -> Option<Bound> {
    deadline.map(|instant| {
        let remaining = (inner.seams.deadline_remaining)(instant);
        Bound::new(inner.seams.mono.clone(), remaining)
    })
}

fn validate_search_inputs(inputs: &SearchInputs) -> Result<(), Error> {
    if inputs.terms.is_empty() {
        return Err(Error::invalid_argument(
            "terms",
            "terms must be a non-empty ordered sequence of strings.",
        ));
    }
    if let Some(coordinates) = inputs.coordinates
        && (!coordinates.latitude.is_finite() || !coordinates.longitude.is_finite())
    {
        return Err(Error::invalid_argument(
            "coordinates",
            "coordinates must hold two finite numbers.",
        ));
    }
    Ok(())
}

fn decode_post_search(
    inner: &Inner,
    outcome: &Outcome,
    state: &crate::exchange::SharedSearch,
    key: &IdempotencyKey,
) -> Result<Search, Error> {
    let builder = builder(inner);
    let meta = outcome.meta.clone();
    let resend_key = {
        let guard = lock_state(state);
        guard.ambiguous.then(|| key.as_str().to_owned())
    };
    if let Some(encoding) = outcome.reply.undecoded_encoding() {
        let error = DecodeError::new(format!(
            "the body has a Content-Encoding the stack did not decode: {encoding}"
        ));
        return Err(builder.unexpected(
            &outcome.exchange,
            &outcome.reply,
            Some(Box::new(error)),
            resend_key.as_deref(),
            outcome.exchange.identity(),
        ));
    }
    let decoded =
        parse_success(&outcome.reply.body).and_then(|wire| decode_search_value(&wire, Some(meta)));
    match decoded {
        Ok(search) => Ok(search),
        Err(error) => Err(builder.unexpected(
            &outcome.exchange,
            &outcome.reply,
            Some(Box::new(error)),
            resend_key.as_deref(),
            outcome.exchange.identity(),
        )),
    }
}

#[expect(
    clippy::too_many_arguments,
    reason = "a search POST's request spec carries its bounds, payload and next state"
)]
fn search_spec(
    inner: &Inner,
    state: &crate::exchange::SharedSearch,
    key: &IdempotencyKey,
    inputs: &SearchInputs,
    wait: Option<Bound>,
    deadline: Option<Bound>,
    perform_search_post: bool,
    conflict_bound: Option<Bound>,
) -> RequestSpec {
    RequestSpec {
        method: "POST",
        path: "/search".to_owned(),
        query: String::new(),
        payload: Some(SearchPayload {
            terms: inputs.terms.clone(),
            inputs: inputs.clone(),
        }),
        idempotency_key: Some(key.clone()),
        max_retries: inner.config.max_retries,
        max_retry_wait: inner.config.max_retry_wait,
        bounds: CallBounds { wait, deadline },
        first_attempt_unbounded: false,
        search: Some(SearchCall {
            state: state.clone(),
            poll: false,
            conflict_bound,
            perform_search_post,
        }),
        delete_search_id: None,
    }
}

pub(crate) async fn perform_search(
    inner: &Arc<Inner>,
    sections: SearchInputs,
    key: IdempotencyKey,
    wait_timeout: Option<Duration>,
    deadline: Option<Instant>,
) -> Result<Search, Error> {
    validate_search_inputs(&sections)?;
    let first_sent_at = (inner.seams.now)();
    let wait_bound = Bound::new(
        inner.seams.mono.clone(),
        wait_timeout.unwrap_or(WAIT_TIMEOUT),
    );
    let deadline = deadline_bound(inner, deadline);
    let state = Arc::new(std::sync::Mutex::new(SearchState::start(
        key.clone(),
        sections.clone(),
        first_sent_at,
        sections.terms.len() > 1,
    )));
    let spec = search_spec(
        inner,
        &state,
        &key,
        &sections,
        Some(wait_bound.clone()),
        deadline.clone(),
        true,
        None,
    );
    let outcome = engine(inner).request(spec).await?;
    let search = decode_post_search(inner, &outcome, &state, &key)?;
    let retry_after = outcome.reply.retry_after(outcome.reply.arrived_at);
    let meta = outcome.meta.clone();
    if search.is_deleted() {
        return Err(builder(inner).deleted_error(
            &outcome.exchange,
            &state,
            &search.id,
            &meta,
            retry_after,
            false,
        ));
    }
    lock_state(&state).started(search.clone(), meta, retry_after);
    if search.is_complete() {
        return Ok(search);
    }
    wait_loop(inner, state, search.id.clone(), wait_bound, deadline, false).await
}

pub(crate) async fn start_search(
    inner: &Arc<Inner>,
    sections: SearchInputs,
    key: IdempotencyKey,
    deadline: Option<Instant>,
) -> Result<Search, Error> {
    validate_search_inputs(&sections)?;
    let first_sent_at = (inner.seams.now)();
    let deadline = deadline_bound(inner, deadline);
    let state = Arc::new(std::sync::Mutex::new(SearchState::start(
        key.clone(),
        sections.clone(),
        first_sent_at,
        true,
    )));
    let conflict_bound = Bound::new(inner.seams.mono.clone(), START_SEARCH_CONFLICT_BUDGET);
    let spec = search_spec(
        inner,
        &state,
        &key,
        &sections,
        None,
        deadline,
        false,
        Some(conflict_bound),
    );
    let outcome = engine(inner).request(spec).await?;
    let search = decode_post_search(inner, &outcome, &state, &key)?;
    let retry_after = outcome.reply.retry_after(outcome.reply.arrived_at);
    let meta = outcome.meta.clone();
    if !search.is_deleted() {
        lock_state(&state).started(search.clone(), meta, retry_after);
    }
    Ok(search)
}

pub(crate) async fn wait_for_search(
    inner: &Arc<Inner>,
    search_id: &str,
    wait_timeout: Option<Duration>,
    deadline: Option<Instant>,
) -> Result<Search, Error> {
    crate::operations::validate_search_id(search_id)?;
    let first_sent_at = (inner.seams.now)();
    let wait_bound = Bound::new(
        inner.seams.mono.clone(),
        wait_timeout.unwrap_or(WAIT_TIMEOUT),
    );
    let deadline = deadline_bound(inner, deadline);
    let state = Arc::new(std::sync::Mutex::new(SearchState::resume(
        search_id,
        first_sent_at,
    )));
    wait_loop(
        inner,
        state,
        search_id.to_owned(),
        wait_bound,
        deadline,
        true,
    )
    .await
}

async fn wait_loop(
    inner: &Arc<Inner>,
    state: crate::exchange::SharedSearch,
    search_id: String,
    wait_bound: Bound,
    deadline: Option<Bound>,
    poll_first_at_once: bool,
) -> Result<Search, Error> {
    let mut poll_index: usize = 0;
    let mut first = poll_first_at_once;
    let mut first_get = poll_first_at_once;
    loop {
        let mut gap = Duration::ZERO;
        if first {
            first = false;
        } else {
            gap = POLL_GAPS.get(poll_index).copied().unwrap_or(POLL_INTERVAL);
            poll_index = poll_index.saturating_add(1);
        }
        if !first_get {
            if wait_bound.expired() || deadline.as_ref().is_some_and(Bound::expired) {
                return Err(builder(inner).wait_timeout_state_error(&state, &search_id, None));
            }
            let bounds = [Some(&wait_bound), deadline.as_ref()];
            let (sleep, cut) = bounded_delay(gap, &bounds);
            let sleep_future = (inner.seams.sleep)(sleep);
            sleep_future.await;
            if cut {
                return Err(builder(inner).wait_timeout_state_error(&state, &search_id, None));
            }
        }
        let key = lock_state(&state).key.clone();
        let spec = RequestSpec {
            method: "GET",
            path: format!("/search/{search_id}"),
            query: String::new(),
            payload: None,
            idempotency_key: key,
            max_retries: inner.config.max_retries,
            max_retry_wait: inner.config.max_retry_wait,
            bounds: CallBounds {
                wait: Some(wait_bound.clone()),
                deadline: deadline.clone(),
            },
            first_attempt_unbounded: first_get,
            search: Some(SearchCall {
                state: state.clone(),
                poll: true,
                conflict_bound: None,
                perform_search_post: false,
            }),
            delete_search_id: None,
        };
        let outcome = engine(inner).request(spec).await?;
        first_get = false;
        let mut completed_meta: ResponseMeta = outcome.meta.clone();
        {
            let guard = lock_state(&state);
            completed_meta.replayed = guard.replayed;
            if completed_meta.idempotency_key.is_none() {
                completed_meta.idempotency_key.clone_from(&guard.key);
            }
        }
        let search = decode_poll_search(inner, &outcome, completed_meta.clone())?;
        let retry_after = outcome.reply.retry_after(outcome.reply.arrived_at);
        lock_state(&state).polled(search.clone(), completed_meta.clone(), retry_after);
        if search.is_deleted() {
            return Err(builder(inner).deleted_error(
                &outcome.exchange,
                &state,
                &search.id,
                &completed_meta,
                retry_after,
                true,
            ));
        }
        if search.is_complete() {
            return Ok(search);
        }
    }
}

fn decode_poll_search(
    inner: &Inner,
    outcome: &Outcome,
    meta: ResponseMeta,
) -> Result<Search, Error> {
    let builder = builder(inner);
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
    let decoded =
        parse_success(&outcome.reply.body).and_then(|wire| decode_search_value(&wire, Some(meta)));
    match decoded {
        Ok(search) => Ok(search),
        Err(error) => Err(builder.unexpected(
            &outcome.exchange,
            &outcome.reply,
            Some(Box::new(error)),
            None,
            outcome.exchange.identity(),
        )),
    }
}
