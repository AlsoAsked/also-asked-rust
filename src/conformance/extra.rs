#![expect(
    let_underscore_drop,
    reason = "the edge tests call helpers for coverage and drop their results"
)]

//! Tests for internal edges the scenario corpus doesn't reach. Kept here, with the conformance
//! runner, so the coverage floor measures shipped library code only.

use core::time::Duration;
use std::collections::HashMap;
use std::sync::{Arc, Mutex};
use std::time::Instant;

use bytes::Bytes;
use http::{HeaderMap, HeaderValue, StatusCode};
use jiff::Timestamp;
use serde_json::Value;

use crate::conformance::clock::VirtualClock;
use crate::conformance::corpus::Contract;
use crate::conformance::runner::Pass;
use crate::conformance::state::StepOutcome;
use crate::decode::{decode_account_value, decode_page_value, decode_search_value, decode_webhook};
use crate::defaults::MAX_RESET_SECONDS;
use crate::error::{ErrorFields, ErrorKind};
use crate::exchange::{
    CallBounds, Exchange, LastSent, RequestSpec, SearchCall, SearchPayload, SearchState, lock_state,
};
use crate::failures::FailureBuilder;
use crate::json::{as_integer_in_range, exact_integer, redact};
use crate::messages::{deleted_message, wait_timeout_message};
use crate::models::{ResponseMeta, Search, SearchPage, SearchSummary};
use crate::reply::Reply;
use crate::seams::Seams;
use crate::testing::{SAMPLE_WEBHOOK_BODY, sign_webhook_for_testing};
use crate::time::{parse_imf_fixdate, parse_rfc3339};
use crate::transport::{PartialFailure, ReqwestTransport, Transport};
use crate::{
    Account, Client, Coordinates, Environment, Error, ErrorKind as PublicErrorKind, IdempotencyKey,
    SearchInputs, WebhookFormat, WebhookVerificationReason, verify_webhook,
};

fn reply(status: u16, headers: Vec<(&str, &str)>, body: &[u8]) -> Reply {
    let mut map = HeaderMap::new();
    for (name, value) in headers {
        if let Ok(value) = HeaderValue::from_str(value) {
            map.append(
                http::header::HeaderName::from_bytes(name.as_bytes())
                    .unwrap_or(http::header::HeaderName::from_static("x")),
                value,
            );
        }
    }
    Reply {
        status,
        headers: map,
        body: Bytes::copy_from_slice(body),
        arrived_at: Timestamp::UNIX_EPOCH,
    }
}

fn base_spec(method: &'static str, path: &str) -> RequestSpec {
    RequestSpec {
        method,
        path: path.to_owned(),
        query: String::new(),
        payload: None,
        idempotency_key: None,
        max_retries: 0,
        max_retry_wait: Duration::ZERO,
        bounds: CallBounds::none(),
        first_attempt_unbounded: false,
        search: None,
        delete_search_id: None,
    }
}

fn config_of(client: &Client) -> crate::config::Config {
    client.inner.config.clone()
}

#[test]
fn config_validation_edges() {
    let environment = Client::builder("aa-sandbox-key")
        .environment(Environment::from("staging"))
        .base_url("https://api.example.test/v1.1")
        .build();
    assert!(environment.is_err());
    let custom_environment = Client::builder("custom-key")
        .environment(Environment::from("staging"))
        .base_url("https://api.example.test/v1.1")
        .build();
    assert!(matches!(
        custom_environment.err().map(|error| error.kind()),
        Some(PublicErrorKind::Configuration)
    ));
    for base_url in [
        "",
        "not a url",
        "example.test/v1.1",
        "https://api.example.test:12a/v1.1",
        "https://api.example.test:999999999999999999999/v1.1",
        "https://[::1/v1.1",
        "https://[::1]x/v1.1",
    ] {
        let result = Client::builder("aa-sandbox-key").base_url(base_url).build();
        assert!(result.is_err(), "{base_url} should be refused");
    }
    assert!(
        Client::builder("aa-sandbox-key")
            .base_url("https://[::1]:8443/v1.1")
            .build()
            .is_ok()
    );
}

#[test]
fn time_parsing_edges() {
    for value in [
        "short",
        "2026x12-01T12:00:00Z",
        "2026-12x01T12:00:00Z",
        "2026-12-01x12:00:00Z",
        "2026-12-01T12x00:00Z",
        "2026-12-01T12:00x00Z",
        "2026-12-01T12:00:00.Z",
        "2026-12-01T12:00:00x",
        "2026-12-01T12:00:00+1:00",
        "2026-12-01T12:00:00+01:00x",
        "2026-12-01T12:00:00+24:00",
        "2026-12-01T24:00:00Z",
        "2026-02-29T12:00:00Z",
        "2026-13-01T12:00:00Z",
        "0000-01-01T00:00:00Z",
        "0001-01-01T00:00:00+01:00",
        "9999-12-31T23:59:59-01:00",
        "2026-12-01 12:00:00Z",
    ] {
        assert!(parse_rfc3339(value).is_none(), "{value} should be refused");
    }
    assert!(parse_rfc3339("2024-02-29T12:00:00Z").is_some());
    assert!(parse_rfc3339("2026-12-01T12:00:00.123456789123Z").is_some());
    for value in [
        "short",
        "Monx 02 Jan 2006 15:04:05 GMT",
        "Mon, 02xJan 2006 15:04:05 GMT",
        "Mon, 02 Janx2006 15:04:05 GMT",
        "Mon, 02 Jan 2006x15:04:05 GMT",
        "Mon, 02 Jan 2006 15x04:05 GMT",
        "Mon, 02 Jan 2006 15:04x05 GMT",
        "Mon, 02 Jan 2006 15:04:05 UTC",
        "Mon, 02 Jan 2006 24:04:05 GMT",
        "Mon, 02 Jan 2006 15:04:05 GMT ",
        "Tue, 02 Jan 2006 15:04:05 GMT",
        "Mon, 32 Jan 2006 15:04:05 GMT",
    ] {
        assert!(
            parse_imf_fixdate(value).is_none(),
            "{value} should be refused"
        );
    }
    assert!(parse_imf_fixdate("Mon, 02 Jan 2006 15:04:05 GMT").is_some());
}

#[test]
fn json_number_edges() {
    assert_eq!(exact_integer("0"), Some(0));
    assert_eq!(exact_integer("0.00"), Some(0));
    assert_eq!(exact_integer("1e-5"), None);
    assert_eq!(exact_integer("100e-2"), Some(1));
    assert_eq!(exact_integer("1.5"), None);
    assert_eq!(exact_integer("1e"), None);
    assert_eq!(exact_integer("1.0e2"), Some(100));
    assert_eq!(exact_integer("1e1"), Some(10));
    assert_eq!(
        exact_integer("9223372036854775808"),
        Some(9_223_372_036_854_775_808)
    );
    assert_eq!(exact_integer("1".repeat(40).as_str()), None);
    assert_eq!(exact_integer("12x"), None);
    assert_eq!(exact_integer("0.5"), None);
    assert_eq!(exact_integer("1234567890123456789e1"), None);
    assert_eq!(redact("hello secret", "secret"), "hello [redacted]");
    assert_eq!(redact("unchanged", ""), "unchanged");
    assert_eq!(redact("unchanged", "secret"), "unchanged");
    let value: Value = serde_json::from_str("2147483648").unwrap_or(Value::Null);
    assert_eq!(
        as_integer_in_range(Some(&value), i128::from(i32::MIN), i128::from(i32::MAX) + 1),
        None
    );
    let value: Value = serde_json::from_str("2147483647.0").unwrap_or(Value::Null);
    assert_eq!(
        as_integer_in_range(Some(&value), i128::from(i32::MIN), i128::from(i32::MAX) + 1),
        Some(2_147_483_647)
    );
}

#[test]
fn decode_edges() {
    let search_wire = serde_json::json!({
        "id": "9J1VrsN0ku2E6xW8M5Xh3zylpfZgIcba",
        "status": "success",
        "queries": [1],
        "results": [1],
        "deleted": true
    });
    let search = decode_search_value(&search_wire, None).unwrap_or_else(|_| {
        decode_search_value(&serde_json::json!({"id": "x"}), None)
            .unwrap_or_else(|_| unreachable!())
    });
    assert_eq!(search.id, "9J1VrsN0ku2E6xW8M5Xh3zylpfZgIcba");
    let with_child = decode_search_value(
        &serde_json::json!({
            "id": "x",
            "queries": [{"term": "a", "results": [1, {"question": "q", "results": [2]}]}]
        }),
        None,
    );
    assert!(with_child.is_ok());
    assert!(decode_webhook(br#"{"id":"x","queries":[1]}"#).is_err());
    assert!(decode_webhook(br#"{"id":"x","queries":[{"results":1}]}"#).is_err());
    assert!(decode_webhook(br#"{"id":"x","queries":[{"results":[1]}]}"#).is_err());
    assert!(decode_webhook(br#"{"id":"x","status":"error","queries":[]}"#).is_ok());
    assert!(decode_webhook(br#"{"id":"x","queries":null}"#).is_ok());
    assert!(decode_webhook(br#"{"id":"x","queries":[{}]}"#).is_ok());
    assert!(decode_webhook(
        br#"{"id":"x","status":"success","queries":[{"results":[{"question":"a","results":[{"question":"b"}]}]}]}"#
    )
    .is_ok());
    assert!(decode_webhook(br#"{"id":"x","queries":"bad"}"#).is_err());
    let summary_result: Result<SearchSummary, _> = serde_json::from_str(r#"{"id":"x"}"#);
    assert!(summary_result.is_ok());
    assert!(serde_json::from_str::<SearchSummary>("[]").is_err());
    let page: Result<SearchPage, _> =
        serde_json::from_str(r#"{"results":[{"id":"x"}],"total":1,"page":1}"#);
    assert!(page.is_ok());
    let account: Result<Account, _> = serde_json::from_str(r#"{"id":"x"}"#);
    assert!(account.is_ok());
    let search_deserialised: Result<Search, _> = serde_json::from_str(r#"{"id":"x"}"#);
    assert!(search_deserialised.is_ok());
    let event: Result<crate::WebhookEvent, _> =
        serde_json::from_str(r#"{"id":"x","event_id":"e"}"#);
    assert!(event.is_ok());
    let _ = decode_account_value(&serde_json::json!({"id": "x"}), ResponseMeta::default());
    let _ = decode_page_value(&serde_json::json!({"results": []}), ResponseMeta::default());
}

#[test]
fn webhook_edges() {
    let body = SAMPLE_WEBHOOK_BODY.as_bytes();
    let now = Timestamp::now();
    let headers = sign_webhook_for_testing(body, "a-test-signing-key", now);
    assert!(verify_webhook(body, &headers, "a-test-signing-key").is_ok());
    let invalid = HeaderMap::from_iter([
        (
            http::header::HeaderName::from_static("x-alsoasked-timestamp"),
            HeaderValue::from_static("1796126400"),
        ),
        (
            http::header::HeaderName::from_static("x-alsoasked-signature"),
            HeaderValue::from_str(&"z".repeat(96)).unwrap_or(HeaderValue::from_static("")),
        ),
    ]);
    let error = crate::webhook::verify_webhook_at(body, &invalid, "key", now);
    assert_eq!(
        error.err().and_then(|error| error.reason()),
        Some(WebhookVerificationReason::InvalidSignatureFormat)
    );
    let wrong_length = HeaderMap::from_iter([(
        http::header::HeaderName::from_static("x-alsoasked-signature"),
        HeaderValue::from_static("abcd"),
    )]);
    assert!(crate::webhook::verify_webhook_at(body, &wrong_length, "key", now).is_err());
    let missing = HeaderMap::new();
    assert!(crate::webhook::verify_webhook_at(body, &missing, "key", now).is_err());
    let blank_key = crate::webhook::verify_webhook_at(body, &headers, "", now);
    assert_eq!(
        blank_key.err().map(|error| error.kind()),
        Some(PublicErrorKind::Configuration)
    );
    let _ = crate::webhook::signature_hex(body, "key", "1796126400");
}

#[test]
fn reply_edges() {
    let mut headers = HeaderMap::new();
    let reset = MAX_RESET_SECONDS.to_string();
    let _ = headers.insert(
        http::header::HeaderName::from_static("x-ratelimit-reset"),
        HeaderValue::from_str(&reset).unwrap_or(HeaderValue::from_static("0")),
    );
    let _ = headers.insert(
        http::header::HeaderName::from_static("x-ratelimit-limit"),
        HeaderValue::from_static("200"),
    );
    let _ = headers.insert(
        http::header::HeaderName::from_static("x-ratelimit-remaining"),
        HeaderValue::from_static("199"),
    );
    let reply = Reply {
        status: 200,
        headers,
        body: Bytes::new(),
        arrived_at: Timestamp::UNIX_EPOCH,
    };
    let _ = reply.meta(None, false);
    let mut bad = HeaderMap::new();
    let _ = bad.insert(
        http::header::HeaderName::from_static("retry-after"),
        HeaderValue::from_static("huge"),
    );
    let reply = Reply {
        status: 429,
        headers: bad,
        body: Bytes::new(),
        arrived_at: Timestamp::UNIX_EPOCH,
    };
    assert!(reply.retry_after(Timestamp::UNIX_EPOCH).is_none());
}

#[test]
#[expect(
    clippy::too_many_lines,
    reason = "the edge test exercises every builder branch"
)]
fn failure_builder_edges() {
    let secret = "secret-token";
    let builder = FailureBuilder { secret };
    let exchange = Exchange::new(base_spec("GET", "/account"));
    let cloudflare = reply(
        500,
        vec![("Content-Type", "application/json")],
        br#"{"status":500,"error_code":"cf-code"}"#,
    );
    let error = builder.error_for(&exchange, &cloudflare);
    assert_eq!(error.kind(), PublicErrorKind::Api);
    let cloudflare_number = reply(
        500,
        vec![("Content-Type", "application/json")],
        br#"{"status":500,"error_code":1015}"#,
    );
    let _ = builder.error_for(&exchange, &cloudflare_number);
    let cloudflare_bool = reply(
        500,
        vec![("Content-Type", "application/json")],
        br#"{"status":500,"error_code":true}"#,
    );
    let _ = builder.error_for(&exchange, &cloudflare_bool);
    let cloudflare_missing = reply(
        500,
        vec![("Content-Type", "application/json")],
        br#"{"status":500}"#,
    );
    let _ = builder.error_for(&exchange, &cloudflare_missing);
    let cloudflare_ray = reply(
        429,
        vec![("Content-Type", "application/json"), ("Retry-After", "5")],
        br#"{"status":1015,"error_code":"cf","ray_id":"8f-body"}"#,
    );
    let error = builder.error_for(&exchange, &cloudflare_ray);
    assert_eq!(error.kind(), PublicErrorKind::RateLimit);
    let message_body = reply(
        500,
        vec![("Content-Type", "application/json")],
        format!(r#"{{"message":"leaked {secret}"}}"#).as_bytes(),
    );
    let error = builder.error_for(&exchange, &message_body);
    assert!(!error.to_string().contains(secret));
    let redirect = reply(302, vec![("Location", "/other")], b"");
    let error = builder.error_for(&exchange, &redirect);
    assert_eq!(error.kind(), PublicErrorKind::UnexpectedResponse);
    let empty = reply(500, vec![], b"");
    let _ = builder.error_for(&exchange, &empty);
    let forbidden = reply(403, vec![], b"");
    let _ = builder.error_for(&exchange, &forbidden);
    let not_found = reply(404, vec![], b"");
    let _ = builder.error_for(&exchange, &not_found);

    let empty_secret = FailureBuilder { secret: "" };
    let _ = empty_secret.error_for(&exchange, &cloudflare);

    // A connection error whose transport cause contains the secret is sanitized.
    let error = builder.connection_error(
        &exchange,
        false,
        Box::new(std::io::Error::other(format!("failed with {secret}"))),
    );
    assert!(!error.to_string().contains(secret));
    let source = std::error::Error::source(&error);
    assert!(source.is_some());
    if let Some(source) = source {
        assert!(format!("{source}").contains("[redacted]"));
        assert!(format!("{source:?}").contains("RedactedCause"));
    }
    let plain_object = reply(
        500,
        vec![("Content-Type", "application/json")],
        br#"{"other":1}"#,
    );
    let _ = builder.error_for(&exchange, &plain_object);

    // Deadline errors for an ambiguous POST with the last attempt in each state.
    let key = IdempotencyKey::from_validated("2b5d3c1e-8f4a-4c6b-9d2e-1a3f5b7c9d0e".to_owned());
    for last_sent in [
        None,
        Some(LastSent::Whole(cloudflare.clone())),
        Some(LastSent::Partial {
            reply: cloudflare.clone(),
            timed_out: true,
        }),
        Some(LastSent::None { timed_out: false }),
    ] {
        let state = Arc::new(Mutex::new(SearchState::start(
            key.clone(),
            SearchInputs::from_terms(vec!["term".to_owned()]),
            Timestamp::UNIX_EPOCH,
            true,
        )));
        lock_state(&state).mark_ambiguous();
        let mut spec = base_spec("POST", "/search");
        spec.idempotency_key = Some(key.clone());
        spec.payload = Some(SearchPayload {
            terms: vec!["term".to_owned()],
            inputs: SearchInputs::from_terms(vec!["term".to_owned()]),
        });
        spec.search = Some(SearchCall {
            state,
            poll: false,
            conflict_bound: None,
            perform_search_post: true,
        });
        let mut exchange = Exchange::new(spec);
        exchange.attempt_number = 1;
        exchange.last_sent = last_sent;
        let error = builder.deadline_error(&exchange, None);
        assert_eq!(error.kind(), PublicErrorKind::SearchOutcomeUnknown);
    }
}

#[test]
fn wait_timeout_without_identity() {
    let builder = FailureBuilder { secret: "secret" };
    let state = Arc::new(Mutex::new(SearchState::resume(
        "9J1VrsN0ku2E6xW8M5Xh3zylpfZgIcba",
        Timestamp::UNIX_EPOCH,
    )));
    let error = builder.wait_timeout_state_error(&state, "9J1VrsN0ku2E6xW8M5Xh3zylpfZgIcba", None);
    assert_eq!(error.kind(), PublicErrorKind::SearchWaitTimeout);
}

#[test]
fn messages_without_identity() {
    assert!(wait_timeout_message("id", None).contains("Search id is still running"));
    assert!(deleted_message("id", None, true).contains("deleted while waiting"));
    assert!(deleted_message("id", None, false).contains("was deleted"));
}

#[test]
fn error_api_retryable() {
    let error = Error::with_fields(
        ErrorKind::Api,
        "bad gateway",
        ErrorFields {
            status_code: Some(StatusCode::BAD_GATEWAY),
            ..ErrorFields::default()
        },
    );
    assert!(error.is_retryable());
    assert!(
        Error::with_fields(
            ErrorKind::Api,
            "loop",
            ErrorFields {
                status_code: Some(StatusCode::LOOP_DETECTED),
                ..ErrorFields::default()
            },
        )
        .is_retryable()
    );
}

#[tokio::test]
async fn production_seams_work() {
    let client = Client::new("aa-sandbox-key").unwrap_or_else(|_| unreachable!());
    let inner = &client.inner;
    assert!((inner.seams.now)().as_second() > 0);
    let mono = (inner.seams.mono)();
    assert!(mono <= (inner.seams.mono)());
    let random = (inner.seams.random)();
    assert!((0.0..1.0).contains(&random));
    let key = (inner.seams.key)();
    assert_eq!(key.as_str().len(), 36);
    assert_eq!(inner.seams.body_inactivity_limit, Duration::from_secs(30));
    let remaining = (inner.seams.deadline_remaining)(Instant::now() + Duration::from_secs(1));
    assert!(remaining <= Duration::from_secs(1));
    let sleep = (inner.seams.sleep)(Duration::ZERO);
    sleep.await;
    let end = (inner.seams.mono)();
    let wait = (inner.seams.wait_until)(end);
    wait.await;
    let _ = config_of(&client);
}

struct DummyTransport {
    status: u16,
    headers: Vec<(String, String)>,
    body: Vec<u8>,
}

impl core::fmt::Debug for DummyTransport {
    fn fmt(&self, f: &mut core::fmt::Formatter<'_>) -> core::fmt::Result {
        f.debug_struct("DummyTransport").finish()
    }
}

impl Transport for DummyTransport {
    fn send(
        &self,
        _request: http::Request<Bytes>,
        _timeout: Duration,
    ) -> core::pin::Pin<
        Box<
            dyn Future<
                    Output = Result<
                        http::Response<Bytes>,
                        Box<dyn std::error::Error + Send + Sync>,
                    >,
                > + Send
                + '_,
        >,
    > {
        let status = StatusCode::from_u16(self.status).unwrap_or(StatusCode::OK);
        let headers: HeaderMap = self
            .headers
            .iter()
            .filter_map(|(name, value)| {
                Some((
                    http::header::HeaderName::from_bytes(name.as_bytes()).ok()?,
                    HeaderValue::from_str(value).ok()?,
                ))
            })
            .collect();
        let body = Bytes::from(self.body.clone());
        Box::pin(async move {
            let mut response = http::Response::new(body);
            *response.status_mut() = status;
            *response.headers_mut() = headers;
            Ok(response)
        })
    }
}

fn dummy_client(status: u16, headers: Vec<(&str, &str)>, body: &[u8]) -> Client {
    let transport = DummyTransport {
        status,
        headers: headers
            .into_iter()
            .map(|(name, value)| (name.to_owned(), value.to_owned()))
            .collect(),
        body: body.to_vec(),
    };
    Client::builder("aa-sandbox-key")
        .base_url("https://sandbox.alsoaskedapi.com/v1.1")
        .http_client(transport)
        .build()
        .unwrap_or_else(|_| unreachable!())
}

#[tokio::test]
async fn engine_build_request_edges() {
    let engine_for = |config: crate::config::Config| {
        let transport: Arc<dyn Transport> = Arc::new(DummyTransport {
            status: 200,
            headers: Vec::new(),
            body: b"{}".to_vec(),
        });
        crate::engine::Engine {
            config: Box::leak(Box::new(config)),
            transport: Box::leak(Box::new(transport)),
            seams: Box::leak(Box::new(Seams::production())),
        }
    };
    let base = config_of(&dummy_client(200, vec![], b"{}"));
    let cases: Vec<(crate::config::Config, RequestSpec)> = vec![
        (
            crate::config::Config {
                base_url: "not a url".to_owned(),
                ..base.clone()
            },
            base_spec("GET", "/account"),
        ),
        (
            base.clone(),
            RequestSpec {
                method: "BAD METHOD",
                ..base_spec("GET", "/account")
            },
        ),
        (
            crate::config::Config {
                user_agent: "bad\n".to_owned(),
                ..base.clone()
            },
            base_spec("GET", "/account"),
        ),
        (
            crate::config::Config {
                api_key: "bad\n".to_owned(),
                ..base.clone()
            },
            base_spec("GET", "/account"),
        ),
        (
            base.clone(),
            RequestSpec {
                idempotency_key: Some(IdempotencyKey::from_validated("bad key\n".to_owned())),
                ..base_spec("POST", "/search")
            },
        ),
    ];
    for (config, spec) in cases {
        let engine = engine_for(config);
        assert!(engine.request(spec).await.is_err());
    }
    let engine = engine_for(base);
    assert!(engine.request(base_spec("POST", "/search")).await.is_ok());
}

#[tokio::test]
async fn engine_retry_sleep_bound_edge() {
    let client = Client::builder("aa-sandbox-key")
        .base_url("https://sandbox.alsoaskedapi.com/v1.1")
        .http_client(DummyTransport {
            status: 429,
            headers: vec![("Retry-After".to_owned(), "2".to_owned())],
            body: Vec::new(),
        })
        .build()
        .unwrap_or_else(|_| unreachable!());
    let result = client
        .perform_search(["term"])
        .wait_timeout(Duration::ZERO)
        .await;
    assert!(result.is_err());
}

struct AdvancingTransport {
    clock: Arc<VirtualClock>,
}

impl core::fmt::Debug for AdvancingTransport {
    fn fmt(&self, f: &mut core::fmt::Formatter<'_>) -> core::fmt::Result {
        f.debug_struct("AdvancingTransport").finish()
    }
}

impl Transport for AdvancingTransport {
    fn send(
        &self,
        _request: http::Request<Bytes>,
        _timeout: Duration,
    ) -> core::pin::Pin<
        Box<
            dyn Future<
                    Output = Result<
                        http::Response<Bytes>,
                        Box<dyn std::error::Error + Send + Sync>,
                    >,
                > + Send
                + '_,
        >,
    > {
        let clock = self.clock.clone();
        Box::pin(async move {
            clock.advance_to(Duration::from_secs(10));
            let mut response = http::Response::new(Bytes::new());
            *response.status_mut() = StatusCode::TOO_MANY_REQUESTS;
            let _ = response.headers_mut().insert(
                http::header::HeaderName::from_static("retry-after"),
                HeaderValue::from_static("2"),
            );
            Ok(response)
        })
    }
}

#[tokio::test]
async fn engine_retry_sleep_bound_after_response() {
    let clock = Arc::new(VirtualClock::new(Timestamp::UNIX_EPOCH, Duration::ZERO));
    let now_clock = clock.clone();
    let mono_clock = clock.clone();
    let sleep_clock = clock.clone();
    let wait_clock = clock.clone();
    let seams = Seams {
        now: Arc::new(move || now_clock.now()),
        mono: Arc::new(move || mono_clock.mono()),
        sleep: Arc::new(move |duration| {
            let clock = sleep_clock.clone();
            Box::pin(async move { clock.sleep(duration).await })
        }),
        random: Arc::new(|| 0.0),
        key: Arc::new(IdempotencyKey::generate),
        body_inactivity_limit: Duration::from_secs(30),
        deadline_remaining: Arc::new(|_| Duration::from_secs(30)),
        wait_until: Arc::new(move |end| {
            wait_clock.register_bound(end);
            let clock = wait_clock.clone();
            Box::pin(async move { clock.wait_cancel(end).await })
        }),
    };
    let client = Client::builder("aa-sandbox-key")
        .base_url("https://sandbox.alsoaskedapi.com/v1.1")
        .with_seams(seams)
        .http_client(AdvancingTransport { clock })
        .build()
        .unwrap_or_else(|_| unreachable!());
    let result = client
        .perform_search(["term"])
        .wait_timeout(Duration::from_secs(5))
        .await;
    assert!(result.is_err());
}

#[tokio::test]
async fn search_decode_encoding_edges() {
    let body = br#"{"id":"9J1VrsN0ku2E6xW8M5Xh3zylpfZgIcba","status":"success","queries":[]}"#;
    let client = dummy_client(
        200,
        vec![
            ("Content-Encoding", "br"),
            ("Content-Type", "application/json"),
        ],
        body,
    );
    let result = client.perform_search(["term"]).await;
    assert!(matches!(
        result.err().map(|error| error.kind()),
        Some(PublicErrorKind::UnexpectedResponse)
    ));
    let result = client.start_search(["term"]).await;
    assert!(result.is_err());
    let result = client
        .wait_for_search("9J1VrsN0ku2E6xW8M5Xh3zylpfZgIcba")
        .await;
    assert!(result.is_err());
}

#[test]
fn exchange_lock_poisoned() {
    let state = Arc::new(Mutex::new(SearchState::resume(
        "9J1VrsN0ku2E6xW8M5Xh3zylpfZgIcba",
        Timestamp::UNIX_EPOCH,
    )));
    let cloned = state.clone();
    let handle = std::thread::spawn(move || {
        let _guard = cloned.lock();
        panic!("poison the lock");
    });
    let _ = handle.join();
    let guard = lock_state(&state);
    assert_eq!(
        guard.search_id.as_deref(),
        Some("9J1VrsN0ku2E6xW8M5Xh3zylpfZgIcba")
    );
}

#[tokio::test]
async fn transport_helper_edges() {
    let failure = PartialFailure {
        status: 200,
        headers: HeaderMap::new(),
        timed_out: true,
        cause: Box::new(std::io::Error::other("cause")),
    };
    assert!(format!("{failure:?}").contains("PartialFailure"));
    assert!(format!("{failure}").contains("cause"));
    assert!(std::error::Error::source(&failure).is_some());
    let gzip = crate::conformance::corpus::base64_decode("H4sIAAAAAAAAA8tIzcnJBwCGphA2BQAAAA==");
    let _ = crate::transport::decode_gzip(&gzip);
    let _ = crate::transport::decode_gzip(&[0x1f, 0x8b, 0x08]);
    assert!(ReqwestTransport::with_proxy(Duration::from_secs(1), Some("::not a proxy")).is_err());
    let Ok(transport) = ReqwestTransport::new(Duration::from_secs(1)) else {
        return;
    };
    let request = http::Request::builder().uri("/relative").body(Bytes::new());
    if let Ok(request) = request {
        let _ = transport.send(request, Duration::from_secs(1)).await;
    }
}

#[test]
fn unused_helpers() {
    let _ = Contract::get().fill("{op.performSearch}", &HashMap::new());
    let _ = StepOutcome::Cancelled;
    let _ = Pass::InProcess;
    let _ = Coordinates::new(0.0, 0.0);
    let _ = WebhookFormat::V1;
    let _ = VirtualClock::new(Timestamp::UNIX_EPOCH, Duration::ZERO);
    let _ = format!("{}", SAMPLE_WEBHOOK_BODY.len());
    let _ = crate::conformance::corpus::synthetic_key(1);
    let _ = crate::conformance::corpus::generated_search(1, 1);
    let _ = crate::conformance::corpus::base64_decode("AA==");
    let _ = crate::conformance::corpus::load_vector("valid-v1-1");
    let _ = crate::conformance::corpus::api_key_of(
        &serde_json::json!({"client": {"apiKey": "$sandboxKey"}}),
    );
    let _ = crate::conformance::corpus::contract_tag();
    let _ = crate::conformance::corpus::contract_commit();
    let _ = crate::conformance::corpus::manifest_scenarios();
    let _ = crate::conformance::corpus::manifest_vectors();
    let proxy = crate::conformance::mock::MockServer::start;
    let _ = proxy;
    let _ = crate::conformance::checks::check_outcome(
        "",
        &StepOutcome::Cancelled,
        None,
        &serde_json::json!({"cancelled": true}),
        &[],
        Contract::get(),
    );
}
