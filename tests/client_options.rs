//! The logger option and per-call client overrides.

use core::future::Future;
use core::pin::Pin;
use std::collections::VecDeque;
use std::sync::atomic::{AtomicUsize, Ordering};
use std::sync::{Arc, Mutex};
use std::time::Duration;

use alsoasked::{Client, ErrorKind, Transport};
use bytes::Bytes;

const API_KEY: &str = "aa-sandbox-key";
const BASE_URL: &str = "https://api.example.test/v1.1";
const ACCOUNT_BODY: &str = r#"{"id":"6G8QgoK9ar0E1pB7Rl0LN5mxljdAvBWb","name":"Example","email":"example@example.com","plan_type":"pro","credits":110,"web_credits":100,"api_credits":10,"credits_reset_at":"2023-02-01T00:00:00+00:00","registered_at":"2023-01-01T00:00:00+00:00"}"#;

type BoxError = Box<dyn std::error::Error + Send + Sync>;
type ResponseSpec = (u16, Vec<(String, String)>, Vec<u8>);
type ResponseFuture<'a> =
    Pin<Box<dyn Future<Output = Result<http::Response<Bytes>, BoxError>> + Send + 'a>>;

#[derive(Clone, Debug)]
struct ScriptedTransport {
    state: Arc<State>,
}

#[derive(Debug, Default)]
struct State {
    responses: Mutex<VecDeque<ResponseSpec>>,
    timeouts: Mutex<Vec<Duration>>,
    calls: AtomicUsize,
}

impl Transport for ScriptedTransport {
    fn send(&self, _request: http::Request<Bytes>, timeout: Duration) -> ResponseFuture<'_> {
        if let Ok(mut timeouts) = self.state.timeouts.lock() {
            timeouts.push(timeout);
        }
        self.state.calls.fetch_add(1, Ordering::Relaxed);
        let next = self
            .state
            .responses
            .lock()
            .ok()
            .and_then(|mut queue| queue.pop_front());
        let (status, headers, body) = next.unwrap_or_else(account_response);
        Box::pin(async move {
            let mut response = http::Response::new(Bytes::from(body));
            *response.status_mut() = http::StatusCode::from_u16(status)
                .unwrap_or(http::StatusCode::INTERNAL_SERVER_ERROR);
            for (name, value) in headers {
                if let (Ok(name), Ok(value)) = (
                    http::header::HeaderName::from_bytes(name.as_bytes()),
                    http::header::HeaderValue::from_str(&value),
                ) {
                    response.headers_mut().append(name, value);
                }
            }
            Ok(response)
        })
    }
}

fn response(status: u16, headers: &[(&str, &str)], body: &[u8]) -> ResponseSpec {
    (
        status,
        headers
            .iter()
            .map(|(name, value)| ((*name).to_owned(), (*value).to_owned()))
            .collect(),
        body.to_vec(),
    )
}

fn account_response() -> ResponseSpec {
    response(
        200,
        &[("Content-Type", "application/json")],
        ACCOUNT_BODY.as_bytes(),
    )
}

fn server_error_response() -> ResponseSpec {
    response(
        500,
        &[("Content-Type", "application/json")],
        br#"{"status":"internal_server"}"#,
    )
}

fn rate_limit_response() -> ResponseSpec {
    response(
        429,
        &[("Content-Type", "application/json"), ("Retry-After", "1")],
        br#"{"status":"rate_limit_exceeded"}"#,
    )
}

fn scripted(responses: Vec<ResponseSpec>) -> (ScriptedTransport, Arc<State>) {
    let state = Arc::new(State {
        responses: Mutex::new(responses.into()),
        ..State::default()
    });
    (
        ScriptedTransport {
            state: Arc::clone(&state),
        },
        state,
    )
}

fn client(transport: ScriptedTransport) -> Client {
    Client::builder(API_KEY)
        .base_url(BASE_URL)
        .http_client(transport)
        .build()
        .unwrap_or_else(|error| panic!("client: {error}"))
}

#[tokio::test]
async fn logger_reports_attempts_responses_and_retries_without_the_api_key() {
    let (transport, state) = scripted(vec![server_error_response(), account_response()]);
    let entries = Arc::new(Mutex::new(Vec::new()));
    let sink = Arc::clone(&entries);
    let logged = Client::builder(API_KEY)
        .base_url(BASE_URL)
        .http_client(transport)
        .max_retries(1)
        .logger(move |message| {
            if let Ok(mut entries) = sink.lock() {
                entries.push(message.to_owned());
            }
        })
        .build()
        .unwrap_or_else(|error| panic!("client: {error}"));
    let account = logged
        .get_account()
        .await
        .unwrap_or_else(|error| panic!("account: {error}"));
    assert_eq!(account.credits, 110);
    let entries = entries
        .lock()
        .map(|entries| entries.clone())
        .unwrap_or_default();
    assert!(
        entries
            .iter()
            .any(|entry| entry.contains("request GET /account (attempt 1"))
    );
    assert!(
        entries
            .iter()
            .any(|entry| entry.contains("response GET /account -> 500"))
    );
    assert!(
        entries
            .iter()
            .any(|entry| entry.contains("retrying GET /account after 500"))
    );
    assert!(
        entries
            .iter()
            .any(|entry| entry.contains("response GET /account -> 200"))
    );
    assert!(entries.iter().all(|entry| !entry.contains(API_KEY)));
    assert_eq!(state.calls.load(Ordering::Relaxed), 2);
}

#[tokio::test]
async fn max_retries_override_leaves_the_original_client_unchanged() {
    let (transport, state) = scripted(vec![
        server_error_response(),
        server_error_response(),
        account_response(),
    ]);
    let base = client(transport);
    let no_retries = base.with_max_retries(0);
    let Err(error) = no_retries.get_account().await else {
        panic!("the override should not retry")
    };
    assert_eq!(error.kind(), ErrorKind::Server);
    assert_eq!(state.calls.load(Ordering::Relaxed), 1);

    let account = base
        .get_account()
        .await
        .unwrap_or_else(|error| panic!("base client: {error}"));
    assert_eq!(account.credits, 110);
    assert_eq!(state.calls.load(Ordering::Relaxed), 3);
}

#[tokio::test]
async fn request_timeout_override_reaches_the_transport() {
    let (transport, state) = scripted(vec![account_response(), account_response()]);
    let base = client(transport);
    let timed = base.with_request_timeout(Duration::from_millis(1234));
    if let Err(error) = timed.get_account().await {
        panic!("timed client: {error}");
    }
    if let Err(error) = base.get_account().await {
        panic!("base client: {error}");
    }
    let timeouts = state
        .timeouts
        .lock()
        .map(|timeouts| timeouts.clone())
        .unwrap_or_default();
    assert_eq!(
        timeouts,
        vec![Duration::from_millis(1234), Duration::from_secs(30)]
    );
}

#[tokio::test]
async fn max_retry_wait_override_refuses_a_long_rate_limit_at_once() {
    let (transport, state) = scripted(vec![rate_limit_response()]);
    let zero_wait = client(transport).with_max_retry_wait(Duration::ZERO);
    let Err(error) = zero_wait.get_account().await else {
        panic!("the rate limit should fail at once")
    };
    assert_eq!(error.kind(), ErrorKind::RateLimit);
    assert_eq!(state.calls.load(Ordering::Relaxed), 1);
}

#[tokio::test]
async fn zero_request_timeout_is_an_invalid_argument_before_sending() {
    let (transport, state) = scripted(vec![account_response()]);
    let base = client(transport);
    let invalid = base.with_request_timeout(Duration::ZERO);
    let Err(error) = invalid.perform_search(["term"]).await else {
        panic!("a zero timeout should be refused")
    };
    assert_eq!(error.kind(), ErrorKind::InvalidArgument);
    assert_eq!(error.argument(), Some("request_timeout"));
    assert_eq!(state.calls.load(Ordering::Relaxed), 0);

    if let Err(error) = base.get_account().await {
        panic!("base client: {error}");
    }
    assert_eq!(state.calls.load(Ordering::Relaxed), 1);
}
