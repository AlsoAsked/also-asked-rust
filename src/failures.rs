//! Building the contract's errors from a response or a failed attempt.

use core::fmt;
use core::time::Duration;
use std::error::Error as StdError;

use serde_json::Value;

use crate::IdempotencyKey;
use crate::decode::decode_field_errors;
use crate::defaults::IDEMPOTENCY_KEY_RETENTION;
use crate::error::{Error, ErrorFields, ErrorKind};
use crate::exchange::{Exchange, PendingPost, SharedSearch, lock_state};
use crate::json::redact;
use crate::messages::{
    RequestIdentity, connection_message, deadline_message, decode_failure_message, deleted_message,
    outcome_unknown_message, redirect_message, request_suffix, search_known_suffix,
    wait_timeout_message,
};
use crate::models::{FieldError, ResponseMeta, Search};
use crate::reply::Reply;

/// A sanitized cause that never includes a secret.
#[derive(Debug)]
struct RedactedCause {
    message: String,
}

impl fmt::Display for RedactedCause {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(&self.message)
    }
}

impl StdError for RedactedCause {}

fn sanitize_cause(
    cause: Box<dyn StdError + Send + Sync>,
    secret: &str,
) -> Box<dyn StdError + Send + Sync> {
    let text = cause.to_string();
    if secret.is_empty() || !text.contains(secret) {
        return cause;
    }
    Box::new(RedactedCause {
        message: redact(&text, secret),
    })
}

fn redact_identity(mut identity: RequestIdentity, secret: &str) -> RequestIdentity {
    if secret.is_empty() {
        return identity;
    }
    identity.request_ids = identity
        .request_ids
        .iter()
        .map(|value| redact(value, secret))
        .collect();
    identity.ray_ids = identity
        .ray_ids
        .iter()
        .map(|value| redact(value, secret))
        .collect();
    identity
}

fn redact_meta(mut meta: ResponseMeta, secret: &str) -> ResponseMeta {
    if secret.is_empty() {
        return meta;
    }
    meta.request_id = meta.request_id.map(|value| redact(&value, secret));
    meta.ray_id = meta.ray_id.map(|value| redact(&value, secret));
    meta
}

fn meta_fields(meta: Option<&ResponseMeta>, fields: &mut ErrorFields) {
    if let Some(meta) = meta {
        fields.credits = meta.credits;
        fields.rate_limit.clone_from(&meta.rate_limit);
        fields.ray_id.clone_from(&meta.ray_id);
    }
}

fn ceil_seconds(duration: Duration) -> u64 {
    duration.as_secs()
}

/// The builder of every request error, with the client's API key for redaction.
pub(crate) struct FailureBuilder<'a> {
    pub secret: &'a str,
}

impl FailureBuilder<'_> {
    fn meta_of(&self, reply: &Reply, key: Option<&IdempotencyKey>) -> ResponseMeta {
        redact_meta(reply.meta(key, reply.replayed()), self.secret)
    }

    fn untyped_message(
        &self,
        reply: &Reply,
        body: Option<&serde_json::Map<String, Value>>,
        retry_after: Option<Duration>,
    ) -> String {
        let status = reply.status;
        if let Some(body) = body {
            let status_value = body.get("status");
            if let Some(status_value) = status_value
                && crate::json::as_int64(Some(status_value)).is_some()
            {
                let code = body.get("error_code").map_or_else(
                    || "unknown".to_owned(),
                    |value| match value {
                        Value::String(text) => redact(text, self.secret),
                        Value::Number(number) => number.to_string(),
                        _ => "unknown".to_owned(),
                    },
                );
                let ray = reply
                    .observed_ray_id()
                    .map_or_else(|| "unknown".to_owned(), |value| redact(&value, self.secret));
                if status == 429
                    && let Some(delay) = retry_after
                {
                    return format!(
                        "Cloudflare returned error {code} ({status}). Ray ID {ray}. Retry after {} seconds.",
                        ceil_seconds(delay)
                    );
                }
                return format!("Cloudflare returned error {code} ({status}). Ray ID {ray}.");
            }
        }
        if status == 404 || status == 405 {
            return format!(
                "The AlsoAsked API didn't send this {status} response. Check the base URL and the HTTP method."
            );
        }
        if status == 403 {
            let content_type = reply.header("Content-Type").map_or_else(
                || "no content type".to_owned(),
                |value| redact(value, self.secret),
            );
            return format!(
                "The request was blocked before it reached the AlsoAsked API ({status}, {content_type})."
            );
        }
        match reply.header("Content-Type") {
            None => format!("The AlsoAsked API returned {status} with an empty body."),
            Some(content_type) => format!(
                "The AlsoAsked API returned {status} with a {} body.",
                redact(content_type, self.secret)
            ),
        }
    }

    fn trailing_hint(
        kind: ErrorKind,
        typed_message: Option<&str>,
        reply: &Reply,
        body: Option<&serde_json::Map<String, Value>>,
        retry_after: Option<Duration>,
    ) -> String {
        if kind != ErrorKind::RateLimit {
            return String::new();
        }
        let states_wait = reply.status == 429
            && retry_after.is_some()
            && body
                .and_then(|body| body.get("status"))
                .is_some_and(|value| crate::json::as_int64(Some(value)).is_some());
        if typed_message.is_none() && states_wait {
            return String::new();
        }
        match retry_after {
            None => " The response had no Retry-After; wait before retrying.".to_owned(),
            Some(delay) => format!(" Retry after {} seconds.", ceil_seconds(delay)),
        }
    }

    /// The error of a non-2xx response, without the POST outcome rule.
    #[expect(
        clippy::too_many_lines,
        reason = "the one place that classifies a non-2xx response and fills its error fields"
    )]
    pub(crate) fn response_error(&self, exchange: &Exchange, reply: &Reply) -> Error {
        let identity = redact_identity(exchange.identity(), self.secret);
        let key = exchange.spec.idempotency_key.as_ref();
        let meta = self.meta_of(reply, key);
        let retry_after = reply.retry_after(reply.arrived_at);
        if reply.is_redirect() {
            return self.unexpected(exchange, reply, None, None, identity);
        }
        let typed = reply.typed();
        let body_type = typed.error_type.as_deref();
        let body = typed.object.as_ref();
        let typed_message = body
            .and_then(|body| body.get("message"))
            .and_then(Value::as_str)
            .map(|message| redact(message, self.secret));
        let mut kind = match body_type {
            Some("missing_api_key" | "api_access_disabled" | "invalid_api_key") => {
                ErrorKind::Authentication
            }
            Some("insufficient_plan") => ErrorKind::InsufficientPlan,
            Some("insufficient_credits") => ErrorKind::InsufficientCredits,
            Some("invalid_body") => ErrorKind::BadRequest,
            Some("not_found") => ErrorKind::NotFound,
            Some("unknown_endpoint") => ErrorKind::UnknownEndpoint,
            Some("method_not_allowed") => ErrorKind::MethodNotAllowed,
            Some("validation") => ErrorKind::Validation,
            Some("idempotency_key_mismatch") => ErrorKind::IdempotencyKeyMismatch,
            Some("rate_limit_exceeded") => ErrorKind::RateLimit,
            Some("internal_server") => ErrorKind::Server,
            _ => ErrorKind::Api,
        };
        let retryable;
        if reply.status == 429 {
            kind = ErrorKind::RateLimit;
            retryable = true;
        } else if kind == ErrorKind::RateLimit || kind == ErrorKind::Server {
            retryable = true;
        } else if kind == ErrorKind::Api {
            retryable = crate::retry::is_retryable_server_status(reply.status);
        } else {
            retryable = false;
        }
        let body_message = typed_message
            .clone()
            .unwrap_or_else(|| self.untyped_message(reply, body, retry_after));
        let performed_id = exchange.performed_search_id();
        let performed_id = performed_id.map(|id| redact(&id, self.secret));
        let known_suffix = if kind == ErrorKind::NotFound {
            String::new()
        } else {
            search_known_suffix(performed_id.as_deref())
        };
        let message = format!(
            "{body_message}{}{}{}",
            Self::trailing_hint(kind, typed_message.as_deref(), reply, body, retry_after),
            known_suffix,
            request_suffix(&identity)
        );
        if let Some(state) = exchange.search_state() {
            lock_state(&state).remember_response(meta.clone(), identity.clone());
        }
        let content_type = if body_type.is_none() {
            reply.content_type(self.secret)
        } else {
            None
        };
        let body_excerpt = if body_type.is_none() {
            Some(reply.body_excerpt(self.secret))
        } else {
            None
        };
        let mut fields = ErrorFields {
            error_type: body_type.map(|value| redact(value, self.secret)),
            status_code: http::StatusCode::from_u16(reply.status).ok(),
            request_ids: identity.request_ids.clone(),
            ray_ids: identity.ray_ids.clone(),
            attempts: Some(exchange.attempt_number),
            retry_after,
            idempotency_key: exchange.spec.idempotency_key.clone(),
            content_type,
            body_excerpt,
            search_id: exchange
                .search_id()
                .map(|value| redact(&value, self.secret)),
            retryable: Some(retryable && performed_id.is_none()),
            ..ErrorFields::default()
        };
        meta_fields(Some(&meta), &mut fields);
        if kind == ErrorKind::MethodNotAllowed {
            fields.allow = reply
                .header("Allow")
                .map(|value| redact(value, self.secret));
        } else if kind == ErrorKind::Validation {
            fields.field_errors = body
                .and_then(|body| body.get("errors"))
                .map(|errors| decode_field_errors(Some(errors)))
                .unwrap_or_default()
                .into_iter()
                .map(|field_error| FieldError {
                    field: field_error.field.map(|value| redact(&value, self.secret)),
                    message: redact(&field_error.message, self.secret),
                })
                .collect();
        }
        Error::with_fields(kind, message, fields)
    }

    /// The error of a response that isn't a success, applying the POST outcome rule.
    pub(crate) fn error_for(&self, exchange: &Exchange, reply: &Reply) -> Error {
        let pending = exchange.ambiguous_post();
        let error = self.response_error(exchange, reply);
        if let Some(pending) = pending {
            let typed_type = reply.typed().error_type;
            let proves_no_search = matches!(
                (reply.status, typed_type.as_deref()),
                (400, Some("invalid_body"))
                    | (402, Some("insufficient_credits"))
                    | (422, Some("validation" | "idempotency_key_mismatch"))
            );
            if reply.is_redirect() || !proves_no_search {
                return self.outcome_unknown(
                    exchange,
                    &pending,
                    Some(reply),
                    Box::new(error),
                    None,
                );
            }
        }
        error
    }

    /// The error for a complete 2xx body that doesn't decode.
    pub(crate) fn unexpected(
        &self,
        exchange: &Exchange,
        reply: &Reply,
        cause: Option<Box<dyn StdError + Send + Sync>>,
        resend_key: Option<&str>,
        identity: RequestIdentity,
    ) -> Error {
        let identity = redact_identity(identity, self.secret);
        let key = exchange.spec.idempotency_key.as_ref();
        let meta = self.meta_of(reply, key);
        let performed_id = exchange
            .performed_search_id()
            .map(|id| redact(&id, self.secret));
        let location = if reply.is_redirect() {
            reply
                .header("Location")
                .map(|value| redact(value, self.secret))
        } else {
            None
        };
        let encoding = reply
            .undecoded_encoding()
            .map(|value| redact(&value, self.secret));
        let message = if reply.is_redirect() {
            redirect_message(location.as_deref(), &identity, performed_id.as_deref())
        } else {
            decode_failure_message(
                reply.status,
                &identity,
                resend_key,
                encoding.as_deref(),
                performed_id.as_deref(),
            )
        };
        let retry_after = reply.retry_after(reply.arrived_at);
        if let Some(state) = exchange.search_state() {
            lock_state(&state).remember_response(meta.clone(), identity.clone());
        }
        let mut fields = ErrorFields {
            status_code: http::StatusCode::from_u16(reply.status).ok(),
            request_ids: identity.request_ids.clone(),
            ray_ids: identity.ray_ids.clone(),
            attempts: Some(exchange.attempt_number),
            retry_after,
            idempotency_key: exchange.spec.idempotency_key.clone(),
            content_type: reply.content_type(self.secret),
            body_excerpt: Some(reply.body_excerpt(self.secret)),
            location,
            search_id: exchange
                .search_id()
                .map(|value| redact(&value, self.secret)),
            retryable: Some(false),
            cause: cause.map(|cause| sanitize_cause(cause, self.secret)),
            ..ErrorFields::default()
        };
        meta_fields(Some(&meta), &mut fields);
        Error::with_fields(ErrorKind::UnexpectedResponse, message, fields)
    }

    /// The outcome-unknown error for a POST whose outcome is unknown.
    pub(crate) fn outcome_unknown(
        &self,
        exchange: &Exchange,
        pending: &PendingPost,
        reply: Option<&Reply>,
        cause: Box<dyn StdError + Send + Sync>,
        identity_override: Option<RequestIdentity>,
    ) -> Error {
        let identity = redact_identity(
            identity_override.unwrap_or_else(|| exchange.identity()),
            self.secret,
        );
        let last = reply.or(exchange.last_reply.as_ref());
        let meta = last.map(|reply| self.meta_of(reply, Some(&pending.key)));
        let retry_after = last.and_then(|reply| reply.retry_after(reply.arrived_at));
        let conflict = last.is_some_and(|reply| {
            reply.status == 409
                && reply.typed().error_type.as_deref() == Some("idempotency_key_in_progress")
        });
        let guard = lock_state(&pending.state);
        let first_sent_at = guard.first_sent_at;
        let inputs = guard.inputs.clone();
        let search_id = guard.search_id.clone().map(|id| redact(&id, self.secret));
        drop(guard);
        let message = outcome_unknown_message(
            pending.key.as_str(),
            first_sent_at,
            conflict,
            exchange.attempt_number,
            &identity,
        );
        let retry_before = TimestampAdd::add(first_sent_at, IDEMPOTENCY_KEY_RETENTION);
        let mut fields = ErrorFields {
            idempotency_key: Some(pending.key.clone()),
            search_inputs: Some(inputs),
            first_sent_at: Some(first_sent_at),
            retry_before: Some(retry_before),
            attempts: Some(exchange.attempt_number),
            request_ids: identity.request_ids.clone(),
            ray_ids: identity.ray_ids.clone(),
            retry_after,
            search_id,
            retryable: Some(false),
            cause: Some(sanitize_cause(cause, self.secret)),
            ..ErrorFields::default()
        };
        meta_fields(meta.as_ref(), &mut fields);
        Error::with_fields(ErrorKind::SearchOutcomeUnknown, message, fields)
    }

    /// The connection or timeout error of an attempt that got no whole response.
    pub(crate) fn connection_error(
        &self,
        exchange: &Exchange,
        timed_out: bool,
        cause: Box<dyn StdError + Send + Sync>,
    ) -> Error {
        let identity = redact_identity(exchange.identity(), self.secret);
        let key = exchange.spec.idempotency_key.as_ref();
        let meta = exchange
            .last_reply
            .as_ref()
            .map(|reply| self.meta_of(reply, key));
        let retry_after = exchange
            .last_reply
            .as_ref()
            .and_then(|reply| reply.retry_after(reply.arrived_at));
        let performed_id = exchange
            .performed_search_id()
            .map(|id| redact(&id, self.secret));
        let message = connection_message(timed_out, &identity, performed_id.as_deref());
        let mut fields = ErrorFields {
            request_ids: identity.request_ids.clone(),
            ray_ids: identity.ray_ids.clone(),
            attempts: Some(exchange.attempt_number),
            retry_after,
            idempotency_key: exchange.spec.idempotency_key.clone(),
            search_id: exchange
                .search_id()
                .map(|value| redact(&value, self.secret)),
            retryable: Some(performed_id.is_none()),
            cause: Some(sanitize_cause(cause, self.secret)),
            ..ErrorFields::default()
        };
        meta_fields(meta.as_ref(), &mut fields);
        Error::with_fields(
            if timed_out {
                ErrorKind::ApiTimeout
            } else {
                ErrorKind::ApiConnection
            },
            message,
            fields,
        )
    }

    /// The error of a call whose bound ran out.
    pub(crate) fn deadline_error(&self, exchange: &Exchange, reply: Option<&Reply>) -> Error {
        let key = exchange.spec.idempotency_key.as_ref();
        let effective_reply = reply.or(exchange.last_reply.as_ref());
        let search_state = exchange.search_state().and_then(|state| {
            let search_id = lock_state(&state).search_id.clone()?;
            Some((state, search_id))
        });
        if let Some((state, search_id)) = search_state {
            let (identity, meta, retry_after, last_search, id_key) = {
                let guard = lock_state(&state);
                let before_any_attempt = exchange.attempt_number == 0;
                let identity = if before_any_attempt {
                    guard.last_identity.clone()
                } else {
                    Some(exchange.identity())
                };
                let meta = if before_any_attempt {
                    guard.last_meta.clone()
                } else {
                    effective_reply.map(|reply| self.meta_of(reply, key))
                };
                let retry_after = if before_any_attempt {
                    guard.last_retry_after
                } else {
                    effective_reply.and_then(|reply| reply.retry_after(reply.arrived_at))
                };
                (
                    identity,
                    meta,
                    retry_after,
                    guard.last_search.clone(),
                    guard.key.clone(),
                )
            };
            let shown_id = redact(&search_id, self.secret);
            let identity = redact_identity(
                identity.unwrap_or_else(|| RequestIdentity {
                    request_ids: Vec::new(),
                    ray_ids: Vec::new(),
                    method: exchange.spec.method.as_str().to_owned(),
                    path: exchange.spec.path.clone(),
                    last_response_at: None,
                    last_attempt_at: None,
                }),
                self.secret,
            );
            let message = wait_timeout_message(&shown_id, Some(&identity));
            let meta = meta.map(|value| redact_meta(value, self.secret));
            let mut fields = ErrorFields {
                search_id: Some(shown_id),
                last_search,
                idempotency_key: id_key,
                retry_after,
                attempts: Some(exchange.attempt_number),
                request_ids: identity.request_ids.clone(),
                ray_ids: identity.ray_ids.clone(),
                retryable: Some(false),
                ..ErrorFields::default()
            };
            meta_fields(meta.as_ref(), &mut fields);
            return Error::with_fields(ErrorKind::SearchWaitTimeout, message, fields);
        }
        if let Some(pending) = exchange.ambiguous_post() {
            let cause: Box<dyn StdError + Send + Sync> = match &exchange.last_sent {
                Some(crate::exchange::LastSent::Whole(last_reply)) => {
                    Box::new(self.response_error(exchange, last_reply))
                }
                Some(crate::exchange::LastSent::Partial { reply, timed_out }) => {
                    let _ = (reply, timed_out);
                    Box::new(self.connection_error(exchange, *timed_out, Box::new(DeadlineCause)))
                }
                Some(crate::exchange::LastSent::None { timed_out }) => {
                    Box::new(self.connection_error(exchange, *timed_out, Box::new(DeadlineCause)))
                }
                None => Box::new(DeadlineCause),
            };
            return self.outcome_unknown(exchange, &pending, reply, cause, None);
        }
        if let Some(reply) = reply
            && reply.status == 429
        {
            return self.error_for(exchange, reply);
        }
        let identity = redact_identity(exchange.identity(), self.secret);
        let meta = effective_reply.map(|reply| self.meta_of(reply, key));
        let retry_after = effective_reply.and_then(|reply| reply.retry_after(reply.arrived_at));
        let message = deadline_message(&identity);
        let mut fields = ErrorFields {
            request_ids: identity.request_ids.clone(),
            ray_ids: identity.ray_ids.clone(),
            attempts: Some(exchange.attempt_number),
            retry_after,
            idempotency_key: exchange.spec.idempotency_key.clone(),
            ..ErrorFields::default()
        };
        meta_fields(meta.as_ref(), &mut fields);
        Error::with_fields(ErrorKind::ApiTimeout, message, fields)
    }

    /// The error of a search that was deleted while waiting.
    pub(crate) fn deleted_error(
        &self,
        exchange: &Exchange,
        state: &SharedSearch,
        search_id: &str,
        meta: &ResponseMeta,
        retry_after: Option<Duration>,
        while_waiting: bool,
    ) -> Error {
        let guard = lock_state(state);
        let key = guard.key.clone();
        let identity = guard
            .last_identity
            .clone()
            .map(|value| redact_identity(value, self.secret));
        let meta = redact_meta(meta.clone(), self.secret);
        drop(guard);
        let shown_id = redact(search_id, self.secret);
        let identity =
            identity.unwrap_or_else(|| redact_identity(exchange.identity(), self.secret));
        let message = deleted_message(&shown_id, Some(&identity), while_waiting);
        let mut fields = ErrorFields {
            search_id: Some(shown_id),
            idempotency_key: key,
            retry_after,
            retryable: Some(false),
            request_ids: identity.request_ids.clone(),
            ray_ids: identity.ray_ids.clone(),
            attempts: Some(exchange.attempt_number),
            ..ErrorFields::default()
        };
        meta_fields(Some(&meta), &mut fields);
        Error::with_fields(ErrorKind::SearchDeleted, message, fields)
    }

    /// The error of a wait timeout raised between requests.
    pub(crate) fn wait_timeout_state_error(
        &self,
        state: &SharedSearch,
        search_id: &str,
        identity: Option<RequestIdentity>,
    ) -> Error {
        let guard = lock_state(state);
        let key = guard.key.clone();
        let last_search: Option<Search> = guard.last_search.clone();
        let meta = guard
            .last_meta
            .clone()
            .map(|value| redact_meta(value, self.secret));
        let retry_after = guard.last_retry_after;
        let identity = identity
            .or_else(|| guard.last_identity.clone())
            .map(|value| redact_identity(value, self.secret));
        drop(guard);
        let shown_id = redact(search_id, self.secret);
        let message = wait_timeout_message(&shown_id, identity.as_ref());
        let mut fields = ErrorFields {
            search_id: Some(shown_id),
            last_search,
            idempotency_key: key,
            retry_after,
            retryable: Some(false),
            ..ErrorFields::default()
        };
        if let Some(identity) = &identity {
            fields.request_ids.clone_from(&identity.request_ids);
            fields.ray_ids.clone_from(&identity.ray_ids);
        }
        meta_fields(meta.as_ref(), &mut fields);
        Error::with_fields(ErrorKind::SearchWaitTimeout, message, fields)
    }
}

#[derive(Debug)]
struct DeadlineCause;

impl fmt::Display for DeadlineCause {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str("The call's time limit passed before a response arrived.")
    }
}

impl StdError for DeadlineCause {}

struct TimestampAdd;

impl TimestampAdd {
    fn add(timestamp: jiff::Timestamp, duration: Duration) -> jiff::Timestamp {
        let seconds = i64::try_from(duration.as_secs()).unwrap_or(86_400);
        jiff::Timestamp::from_second(timestamp.as_second().saturating_add(seconds))
            .unwrap_or(timestamp)
    }
}
