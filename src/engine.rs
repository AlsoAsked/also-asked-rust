//! Sending one logical request with the contract's retry policy.

use core::future::poll_fn;
use core::pin::Pin;
use core::task::Poll;
use core::time::Duration;

use bytes::Bytes;
use http::header::{ACCEPT, CONTENT_TYPE, USER_AGENT};
use http::{HeaderValue, Request as HttpRequest};
use serde_json::{Map, Value};

use crate::Error;
use crate::defaults::{
    ASYNC_FIRST_MARGIN, REQUEST_TIMEOUT_OTHER, REQUEST_TIMEOUT_SYNC_POST, SERVER_SYNCHRONOUS_WAIT,
};
use crate::exchange::{Exchange, LastSent, Outcome, Request, Sent, lock_state};
use crate::failures::FailureBuilder;
use crate::retry::{
    Action, Classify, RetryDelay, backoff, bounded_delay, classify, conflict_delay,
    retry_after_delay,
};
use crate::transport::{PartialFailure, is_timeout};

type TransportResult = Result<http::Response<Bytes>, Box<dyn std::error::Error + Send + Sync>>;
type TransportFuture<'a> = Pin<Box<dyn Future<Output = TransportResult> + Send + 'a>>;

fn request_target(spec: &Request) -> String {
    if spec.query.is_empty() {
        spec.path.clone()
    } else {
        format!("{}?{}", spec.path, spec.query)
    }
}

impl crate::client::Inner {
    fn builder(&self) -> FailureBuilder<'_> {
        FailureBuilder {
            secret: &self.config.api_key,
        }
    }

    fn async_flag(&self, exchange: &Exchange) -> bool {
        let Some(search) = &exchange.spec.search else {
            return false;
        };
        let guard = lock_state(&search.state);
        if guard.async_first || guard.ambiguous {
            return true;
        }
        if !search.perform_search_post || exchange.spec.method != http::Method::POST {
            return false;
        }
        let candidate_timeout = self
            .config
            .request_timeout
            .unwrap_or(REQUEST_TIMEOUT_SYNC_POST);
        let threshold = SERVER_SYNCHRONOUS_WAIT.saturating_add(ASYNC_FIRST_MARGIN);
        if candidate_timeout < threshold {
            return true;
        }
        let wait_remaining = exchange
            .spec
            .bounds
            .wait
            .as_ref()
            .map(crate::retry::Bound::remaining);
        if wait_remaining.is_some_and(|remaining| remaining < threshold) {
            return true;
        }
        let deadline_remaining = exchange
            .spec
            .bounds
            .deadline
            .as_ref()
            .map(crate::retry::Bound::remaining);
        deadline_remaining.is_some_and(|remaining| remaining < threshold)
    }

    fn attempt_timeout(&self, exchange: &Exchange, async_flag: bool) -> Duration {
        if let Some(timeout) = self.config.request_timeout {
            return timeout;
        }
        let is_search_post = exchange.spec.method == http::Method::POST
            && exchange.spec.search.is_some()
            && !exchange.is_poll();
        if is_search_post && !async_flag {
            REQUEST_TIMEOUT_SYNC_POST
        } else {
            REQUEST_TIMEOUT_OTHER
        }
    }

    fn search_body(exchange: &Exchange, async_flag: bool) -> Vec<u8> {
        let Some(payload) = &exchange.spec.payload else {
            return Vec::new();
        };
        let mut body = Map::new();
        body.insert(
            "terms".to_owned(),
            Value::Array(
                payload
                    .inputs
                    .terms
                    .iter()
                    .map(|term| Value::String(term.clone()))
                    .collect(),
            ),
        );
        let inputs = &payload.inputs;
        if let Some(language) = &inputs.language {
            body.insert(
                "language".to_owned(),
                Value::String(language.as_str().to_owned()),
            );
        }
        if let Some(region) = &inputs.region {
            body.insert(
                "region".to_owned(),
                Value::String(region.as_str().to_owned()),
            );
        }
        if let Some(depth) = inputs.depth {
            body.insert("depth".to_owned(), Value::from(depth));
        }
        if let Some(fresh) = inputs.fresh {
            body.insert("fresh".to_owned(), Value::Bool(fresh));
        }
        if let Some(notify) = inputs.notify_webhooks {
            body.insert("notify_webhooks".to_owned(), Value::Bool(notify));
        }
        if let Some(coordinates) = &inputs.coordinates {
            body.insert("latitude".to_owned(), Value::from(coordinates.latitude));
            body.insert("longitude".to_owned(), Value::from(coordinates.longitude));
        }
        body.insert("async".to_owned(), Value::Bool(async_flag));
        Value::Object(body).to_string().into_bytes()
    }

    fn build_request(
        &self,
        exchange: &Exchange,
        async_flag: bool,
    ) -> Result<HttpRequest<Bytes>, Error> {
        let spec = &exchange.spec;
        let mut url = format!("{}{}", self.config.base_url, spec.path);
        if !spec.query.is_empty() {
            url.push('?');
            url.push_str(&spec.query);
        }
        let uri = url.parse::<http::Uri>().map_err(|_| {
            Error::configuration("The request URL could not be built from the base URL.")
        })?;
        let mut request = HttpRequest::new(Bytes::new());
        *request.method_mut() = spec.method.clone();
        *request.uri_mut() = uri;
        let headers = request.headers_mut();
        headers.insert(ACCEPT, HeaderValue::from_static("application/json"));
        headers.insert(
            USER_AGENT,
            HeaderValue::from_str(&self.config.user_agent)
                .map_err(|_| Error::configuration("The User-Agent is not a valid header value."))?,
        );
        let mut api_key = HeaderValue::from_str(&self.config.api_key)
            .map_err(|_| Error::configuration("The API key is not a valid header value."))?;
        api_key.set_sensitive(true);
        headers.insert("X-Api-Key", api_key);
        if spec.method == http::Method::POST
            && let Some(key) = &spec.idempotency_key
        {
            headers.insert(
                "Idempotency-Key",
                HeaderValue::from_str(key.as_str()).map_err(|_| {
                    Error::configuration("The idempotency key is not a valid header value.")
                })?,
            );
        }
        if spec.method == http::Method::POST {
            headers.insert(CONTENT_TYPE, HeaderValue::from_static("application/json"));
            *request.body_mut() = Bytes::from(Self::search_body(exchange, async_flag));
        }
        Ok(request)
    }

    fn raise_if_bounded(
        &self,
        exchange: &Exchange,
        reply: Option<&crate::reply::Reply>,
    ) -> Result<(), Error> {
        let builder = self.builder();
        let first_unbounded = exchange.spec.first_attempt_unbounded && exchange.attempt_number == 0;
        let wait_expired = !first_unbounded
            && exchange
                .spec
                .bounds
                .wait
                .as_ref()
                .is_some_and(crate::retry::Bound::expired);
        let deadline_expired = exchange
            .spec
            .bounds
            .deadline
            .as_ref()
            .is_some_and(crate::retry::Bound::expired);
        let conflict_expired = exchange
            .spec
            .search
            .as_ref()
            .and_then(|search| search.conflict_bound.as_ref())
            .is_some_and(crate::retry::Bound::expired)
            && exchange.last_response_is_conflict();
        if wait_expired || deadline_expired || conflict_expired {
            return Err(builder.deadline_error(exchange, reply));
        }
        Ok(())
    }

    /// Sends one logical request with the retry policy.
    #[expect(
        clippy::too_many_lines,
        reason = "the request loop keeps attempt bounds, sending, responses and retries together"
    )]
    pub(crate) async fn request(&self, spec: Request) -> Result<Outcome, Error> {
        self.validate_call_options()?;
        let mut exchange = Exchange::new(spec);
        loop {
            let bound_reply = exchange
                .last_reply
                .as_ref()
                .filter(|reply| reply.status == 429);
            self.raise_if_bounded(&exchange, bound_reply)?;
            exchange.attempt_number = exchange.attempt_number.saturating_add(1);
            let async_flag = self.async_flag(&exchange);
            let base_timeout = self.attempt_timeout(&exchange, async_flag);
            let first_unbounded =
                exchange.spec.first_attempt_unbounded && exchange.attempt_number == 1;
            let mut time_to_headers = base_timeout;
            if !first_unbounded && let Some(bound) = &exchange.spec.bounds.wait {
                time_to_headers = time_to_headers.min(bound.remaining());
            }
            if let Some(bound) = &exchange.spec.bounds.deadline {
                time_to_headers = time_to_headers.min(bound.remaining());
            }
            exchange.last_timeout = time_to_headers;
            let request = self.build_request(&exchange, async_flag)?;
            let target = request_target(&exchange.spec);
            let sent_at = (self.seams.now)();
            exchange.last_attempt_at = Some(sent_at);
            self.log(format_args!(
                "alsoasked: request {} {} (attempt {}, timeout {} ms)",
                exchange.spec.method,
                target,
                exchange.attempt_number,
                time_to_headers.as_millis()
            ));
            let wait_end = if first_unbounded {
                exchange
                    .spec
                    .bounds
                    .deadline
                    .as_ref()
                    .map(crate::retry::Bound::end)
            } else {
                match (
                    exchange
                        .spec
                        .bounds
                        .wait
                        .as_ref()
                        .map(crate::retry::Bound::end),
                    exchange
                        .spec
                        .bounds
                        .deadline
                        .as_ref()
                        .map(crate::retry::Bound::end),
                ) {
                    (Some(left), Some(right)) => Some(left.min(right)),
                    (Some(left), None) => Some(left),
                    (None, Some(right)) => Some(right),
                    (None, None) => None,
                }
            };
            let sent = self.send(request, time_to_headers, wait_end).await;
            match sent {
                Sent::Whole(reply) => {
                    self.log(format_args!(
                        "alsoasked: response {} {} -> {} (attempt {})",
                        exchange.spec.method, target, reply.status, exchange.attempt_number
                    ));
                    exchange.record(&reply);
                    exchange.last_response_at = Some(reply.arrived_at);
                    exchange.last_sent = Some(LastSent::Whole(Box::new(reply.clone())));
                    if let Some(state) = exchange.search_state() {
                        lock_state(&state).remember(exchange.identity());
                    }
                    if let Some(outcome) = self.handle_response(&mut exchange, &reply).await? {
                        return Ok(outcome);
                    }
                }
                Sent::Partial {
                    reply,
                    timed_out,
                    cause,
                } => {
                    self.log(format_args!(
                        "alsoasked: partial response {} {} -> {} ({}) (attempt {})",
                        exchange.spec.method,
                        target,
                        reply.status,
                        if timed_out { "timed out" } else { "failed" },
                        exchange.attempt_number
                    ));
                    exchange.record(&reply);
                    exchange.last_response_at = Some(reply.arrived_at);
                    exchange.last_sent = Some(LastSent::Partial { timed_out });
                    if let Some(state) = exchange.search_state() {
                        lock_state(&state).remember(exchange.identity());
                    }
                    self.handle_failed(&mut exchange, timed_out, cause, Some(&reply))
                        .await?;
                }
                Sent::None { timed_out, cause } => {
                    self.log(format_args!(
                        "alsoasked: no response {} {} ({}) (attempt {})",
                        exchange.spec.method,
                        target,
                        if timed_out { "timed out" } else { "failed" },
                        exchange.attempt_number
                    ));
                    exchange.last_sent = Some(LastSent::None { timed_out });
                    if let Some(state) = exchange.search_state() {
                        lock_state(&state).remember(exchange.identity());
                    }
                    self.handle_failed(&mut exchange, timed_out, cause, None)
                        .await?;
                }
            }
        }
    }

    async fn send(
        &self,
        request: HttpRequest<Bytes>,
        timeout: Duration,
        wait_end: Option<Duration>,
    ) -> Sent {
        let result = if let Some(end) = wait_end {
            let send_future = self.transport.send(request, timeout);
            let wait_future = (self.seams.wait_until)(end);
            match race_bound(send_future, wait_future).await {
                Some(result) => result,
                None => {
                    return Sent::None {
                        timed_out: true,
                        cause: Box::new(std::io::Error::new(
                            std::io::ErrorKind::TimedOut,
                            "The call's time limit passed before a response arrived.",
                        )),
                    };
                }
            }
        } else {
            self.transport.send(request, timeout).await
        };
        match result {
            Ok(response) => {
                let status = response.status().as_u16();
                let headers = response.headers().clone();
                let body = response.into_body();
                let reply = crate::reply::Reply {
                    status,
                    headers,
                    body,
                    arrived_at: (self.seams.now)(),
                    typed: std::sync::OnceLock::new(),
                };
                Sent::Whole(reply)
            }
            Err(error) => match error.downcast::<PartialFailure>() {
                Ok(partial) => {
                    let reply = crate::reply::Reply {
                        status: partial.status,
                        headers: partial.headers,
                        body: Bytes::new(),
                        arrived_at: (self.seams.now)(),
                        typed: std::sync::OnceLock::new(),
                    };
                    if (200..300).contains(&partial.status) {
                        Sent::Partial {
                            reply,
                            timed_out: partial.timed_out,
                            cause: partial.cause,
                        }
                    } else {
                        Sent::Whole(reply)
                    }
                }
                Err(error) => Sent::None {
                    timed_out: is_timeout(error.as_ref()),
                    cause: error,
                },
            },
        }
    }

    async fn handle_response(
        &self,
        exchange: &mut Exchange,
        reply: &crate::reply::Reply,
    ) -> Result<Option<Outcome>, Error> {
        if let Some(search_id) = exchange.spec.delete_search_id.clone()
            && reply.status == 404
            && exchange.attempt_number > 1
            && exchange.saw_uncertain_failure
            && reply.typed().error_type.as_deref() == Some("not_found")
            && self.confirm_deleted(exchange, &search_id).await
        {
            return Ok(Some(Self::done(exchange, reply)));
        }
        let builder = self.builder();
        let typed_status = if reply.status >= 300 {
            reply.typed().error_type.clone()
        } else {
            None
        };
        let retry_after = reply.retry_after(reply.arrived_at);
        let retry_number = if exchange.is_poll() && reply.status == 429 {
            exchange.rate_limit_run
        } else {
            exchange.retry_number.saturating_add(1)
        };
        let conflict_attempt = exchange.conflict_attempt.saturating_add(1);
        let action = classify(&Classify {
            status: reply.status,
            typed_status: typed_status.as_deref(),
            is_post: exchange.is_post(),
            is_poll: exchange.is_poll(),
            retry_after,
            retry_number,
            conflict_attempt,
            max_retry_wait: exchange.spec.max_retry_wait,
        });
        match action {
            Action::Done => Ok(Some(Self::done(exchange, reply))),
            Action::Raise => Err(builder.error_for(exchange, reply)),
            Action::Retry {
                delay,
                ambiguous,
                conflict,
                rate_limited,
            } => {
                if !rate_limited {
                    exchange.saw_uncertain_failure = true;
                }
                if ambiguous {
                    exchange.mark_ambiguous();
                }
                if conflict {
                    exchange.conflict_attempt = exchange.conflict_attempt.saturating_add(1);
                } else if !((exchange.is_poll() && rate_limited) || exchange.use_retry()) {
                    return Err(builder.error_for(exchange, reply));
                }
                self.retry_sleep(exchange, reply, delay, conflict).await?;
                Ok(None)
            }
        }
    }

    async fn retry_sleep(
        &self,
        exchange: &Exchange,
        reply: &crate::reply::Reply,
        delay: RetryDelay,
        conflict: bool,
    ) -> Result<(), Error> {
        let builder = self.builder();
        let search_bounds = exchange
            .spec
            .search
            .as_ref()
            .and_then(|search| search.conflict_bound.clone());
        let mut bounds: Vec<Option<&crate::retry::Bound>> = vec![
            exchange.spec.bounds.wait.as_ref(),
            exchange.spec.bounds.deadline.as_ref(),
        ];
        if conflict && let Some(bound) = search_bounds.as_ref() {
            bounds.push(Some(bound));
        }
        let ended = bounds.iter().flatten().any(|bound| bound.expired());
        if ended {
            return Err(builder.deadline_error(exchange, Some(reply)));
        }
        let delay = match delay {
            RetryDelay::Backoff { retry_number } => backoff(retry_number, (self.seams.random)()),
            RetryDelay::RetryAfter { delay } => retry_after_delay(delay, (self.seams.random)()),
            RetryDelay::Conflict {
                retry_after,
                attempt,
            } => conflict_delay(retry_after, attempt, (self.seams.random)()),
        };
        let (sleep, cut) = bounded_delay(delay, &bounds);
        self.log(format_args!(
            "alsoasked: retrying {} {} after {} in {} ms (attempt {})",
            exchange.spec.method,
            request_target(&exchange.spec),
            reply.status,
            sleep.as_millis(),
            exchange.attempt_number
        ));
        let sleep_future = (self.seams.sleep)(sleep);
        sleep_future.await;
        if cut {
            return Err(builder.deadline_error(exchange, Some(reply)));
        }
        Ok(())
    }

    async fn handle_failed(
        &self,
        exchange: &mut Exchange,
        timed_out: bool,
        cause: Box<dyn std::error::Error + Send + Sync>,
        partial_reply: Option<&crate::reply::Reply>,
    ) -> Result<(), Error> {
        let builder = self.builder();
        exchange.mark_ambiguous();
        exchange.saw_uncertain_failure = true;
        self.raise_if_bounded(exchange, partial_reply)?;
        if !exchange.use_retry() {
            let failure = builder.connection_error(exchange, timed_out, cause);
            return Err(self.connection_outcome(exchange, failure, partial_reply));
        }
        let delay = backoff(exchange.retry_number, (self.seams.random)());
        let bounds = [
            exchange.spec.bounds.wait.as_ref(),
            exchange.spec.bounds.deadline.as_ref(),
        ];
        let (sleep, cut) = bounded_delay(delay, &bounds);
        self.log(format_args!(
            "alsoasked: retrying {} {} after {} in {} ms (attempt {})",
            exchange.spec.method,
            request_target(&exchange.spec),
            if timed_out {
                "timeout"
            } else {
                "connection error"
            },
            sleep.as_millis(),
            exchange.attempt_number
        ));
        let sleep_future = (self.seams.sleep)(sleep);
        sleep_future.await;
        if cut {
            return Err(builder.deadline_error(exchange, partial_reply));
        }
        Ok(())
    }

    fn connection_outcome(
        &self,
        exchange: &Exchange,
        failure: Error,
        partial_reply: Option<&crate::reply::Reply>,
    ) -> Error {
        if let Some(pending) = exchange.ambiguous_post() {
            return self.builder().outcome_unknown(
                exchange,
                &pending,
                partial_reply,
                Box::new(failure),
                None,
            );
        }
        failure
    }

    fn done(exchange: &Exchange, reply: &crate::reply::Reply) -> Outcome {
        Outcome {
            reply: reply.clone(),
            meta: reply.meta(exchange.spec.idempotency_key.as_ref(), reply.replayed()),
            exchange: exchange.snapshot(),
        }
    }

    async fn confirm_deleted(&self, exchange: &Exchange, search_id: &str) -> bool {
        let spec = Request::confirm_get(&self.config, search_id, exchange.spec.bounds.clone());
        let confirmation = Box::pin(self.request(spec)).await;
        let Ok(outcome) = confirmation else {
            return false;
        };
        outcome
            .reply
            .typed()
            .object
            .as_ref()
            .and_then(|object| object.get("deleted").and_then(Value::as_bool))
            == Some(true)
    }
}

/// Polls `send` first, then the call's bound, resolving the bound when it wins.
async fn race_bound(
    mut send: TransportFuture<'_>,
    mut wait: Pin<Box<dyn Future<Output = ()> + Send>>,
) -> Option<TransportResult> {
    poll_fn(|context| {
        if let Poll::Ready(result) = send.as_mut().poll(context) {
            return Poll::Ready(Some(result));
        }
        if wait.as_mut().poll(context).is_ready() {
            return Poll::Ready(None);
        }
        Poll::Pending
    })
    .await
}
