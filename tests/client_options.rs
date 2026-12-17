//! Per-call client overrides, an injected reqwest client builder and tracing diagnostics.

use std::collections::VecDeque;
use std::io::{Read, Write};
use std::net::TcpListener;
use std::sync::atomic::{AtomicUsize, Ordering};
use std::sync::{Arc, Mutex};
use std::time::Duration;

use alsoasked::{Client, ErrorKind};

const API_KEY: &str = "aa-sandbox-key";
const ACCOUNT_BODY: &str = r#"{"id":"6G8QgoK9ar0E1pB7Rl0LN5mxljdAvBWb","name":"Example","email":"example@example.com","plan_type":"pro","credits":110,"web_credits":100,"api_credits":10,"credits_reset_at":"2023-02-01T00:00:00+00:00","registered_at":"2023-01-01T00:00:00+00:00"}"#;

#[derive(Clone)]
struct ResponseSpec {
    status: u16,
    headers: Vec<(String, String)>,
    body: Vec<u8>,
    delay: Duration,
    body_delay: Duration,
}

impl ResponseSpec {
    fn new(status: u16, headers: &[(&str, &str)], body: &[u8]) -> Self {
        Self {
            status,
            headers: headers
                .iter()
                .map(|(name, value)| ((*name).to_owned(), (*value).to_owned()))
                .collect(),
            body: body.to_vec(),
            delay: Duration::ZERO,
            body_delay: Duration::ZERO,
        }
    }

    fn delayed(mut self, delay: Duration) -> Self {
        self.delay = delay;
        self
    }

    fn with_body_delay(mut self, body_delay: Duration) -> Self {
        self.body_delay = body_delay;
        self
    }
}

#[derive(Default)]
struct ServerState {
    responses: Mutex<VecDeque<ResponseSpec>>,
    calls: AtomicUsize,
}

fn serve(responses: Vec<ResponseSpec>) -> (String, Arc<ServerState>) {
    let state = Arc::new(ServerState {
        responses: Mutex::new(responses.into()),
        ..ServerState::default()
    });
    let listener = TcpListener::bind("127.0.0.1:0").unwrap_or_else(|error| panic!("bind: {error}"));
    let address = listener
        .local_addr()
        .unwrap_or_else(|error| panic!("address: {error}"));
    let shared = Arc::clone(&state);
    std::thread::spawn(move || {
        for stream in listener.incoming() {
            let Ok(mut stream) = stream else { break };
            let mut request = [0_u8; 4096];
            drop(stream.read(&mut request));
            shared.calls.fetch_add(1, Ordering::Relaxed);
            let response = shared
                .responses
                .lock()
                .ok()
                .and_then(|mut queue| queue.pop_front())
                .unwrap_or_else(account_response);
            if !response.delay.is_zero() {
                std::thread::sleep(response.delay);
            }
            let reason = http::StatusCode::from_u16(response.status)
                .ok()
                .and_then(|status| status.canonical_reason())
                .unwrap_or("Status");
            let mut head = format!(
                "HTTP/1.1 {} {}\r\nContent-Length: {}\r\nConnection: close\r\n",
                response.status,
                reason,
                response.body.len()
            );
            for (name, value) in &response.headers {
                head.push_str(name);
                head.push_str(": ");
                head.push_str(value);
                head.push_str("\r\n");
            }
            head.push_str("\r\n");
            drop(stream.write_all(head.as_bytes()));
            if !response.body_delay.is_zero() {
                std::thread::sleep(response.body_delay);
            }
            drop(stream.write_all(&response.body));
            drop(stream.flush());
        }
    });
    (format!("http://{address}/v1.1"), state)
}

fn account_response() -> ResponseSpec {
    ResponseSpec::new(
        200,
        &[("Content-Type", "application/json")],
        ACCOUNT_BODY.as_bytes(),
    )
}

fn server_error_response() -> ResponseSpec {
    ResponseSpec::new(
        500,
        &[("Content-Type", "application/json")],
        br#"{"status":"internal_server"}"#,
    )
}

fn rate_limit_response() -> ResponseSpec {
    ResponseSpec::new(
        429,
        &[("Content-Type", "application/json"), ("Retry-After", "1")],
        br#"{"status":"rate_limit_exceeded"}"#,
    )
}

fn injected_builder() -> reqwest::ClientBuilder {
    reqwest::Client::builder()
}

fn client(base_url: &str) -> Client {
    Client::builder(API_KEY)
        .base_url(base_url)
        .http_client(injected_builder())
        .build()
        .unwrap_or_else(|error| panic!("client: {error}"))
}

#[tokio::test]
async fn injected_builder_has_redirects_disabled_by_the_sdk() {
    let redirect = ResponseSpec::new(
        302,
        &[
            ("Location", "/v1.1/account"),
            ("Content-Type", "text/plain"),
        ],
        b"",
    );
    let (base_url, state) = serve(vec![redirect]);
    let client = Client::builder(API_KEY)
        .base_url(&base_url)
        .http_client(reqwest::Client::builder().redirect(reqwest::redirect::Policy::limited(5)))
        .build()
        .unwrap_or_else(|error| panic!("client: {error}"));
    let Err(error) = client.get_account().await else {
        panic!("the redirect should not be followed")
    };
    assert_eq!(error.kind(), ErrorKind::UnexpectedResponse);
    assert_eq!(error.status_code().map(|status| status.as_u16()), Some(302));
    assert_eq!(state.calls.load(Ordering::Relaxed), 1);
}

#[tokio::test]
async fn injected_builder_read_timeout_does_not_cut_off_the_header_wait() {
    let (base_url, _state) = serve(vec![account_response().delayed(Duration::from_millis(150))]);
    let client = Client::builder(API_KEY)
        .base_url(&base_url)
        .http_client(reqwest::Client::builder().read_timeout(Duration::from_millis(50)))
        .max_retries(0)
        .build()
        .unwrap_or_else(|error| panic!("client: {error}"));
    let account = client
        .get_account()
        .await
        .unwrap_or_else(|error| panic!("account: {error}"));
    assert_eq!(account.credits, 110);
}

#[tokio::test]
async fn default_injected_builder_waits_for_delayed_headers_and_body() {
    let (base_url, _state) = serve(vec![
        account_response()
            .delayed(Duration::from_millis(120))
            .with_body_delay(Duration::from_millis(80)),
    ]);
    let client = Client::builder(API_KEY)
        .base_url(&base_url)
        .http_client(reqwest::Client::builder())
        .max_retries(0)
        .build()
        .unwrap_or_else(|error| panic!("client: {error}"));
    let account = client
        .get_account()
        .await
        .unwrap_or_else(|error| panic!("account: {error}"));
    assert_eq!(account.credits, 110);
}

#[tokio::test]
async fn max_retries_override_leaves_the_original_client_unchanged() {
    let (base_url, state) = serve(vec![
        server_error_response(),
        server_error_response(),
        account_response(),
    ]);
    let base = client(&base_url);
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
async fn request_timeout_override_limits_the_attempt() {
    let (base_url, _state) = serve(vec![
        account_response().delayed(Duration::from_millis(150)),
        account_response(),
    ]);
    let base = Client::builder(API_KEY)
        .base_url(&base_url)
        .http_client(injected_builder())
        .max_retries(0)
        .build()
        .unwrap_or_else(|error| panic!("client: {error}"));
    let timed = base.with_request_timeout(Duration::from_millis(50));
    let Err(error) = timed.get_account().await else {
        panic!("the short timeout should fire")
    };
    assert_eq!(error.kind(), ErrorKind::ApiTimeout);
    let account = base
        .get_account()
        .await
        .unwrap_or_else(|error| panic!("base client: {error}"));
    assert_eq!(account.credits, 110);
}

#[tokio::test]
async fn max_retry_wait_override_refuses_a_long_rate_limit_at_once() {
    let (base_url, state) = serve(vec![rate_limit_response()]);
    let zero_wait = client(&base_url).with_max_retry_wait(Duration::ZERO);
    let Err(error) = zero_wait.get_account().await else {
        panic!("the rate limit should fail at once")
    };
    assert_eq!(error.kind(), ErrorKind::RateLimit);
    assert_eq!(state.calls.load(Ordering::Relaxed), 1);
}

#[tokio::test]
async fn zero_request_timeout_is_an_invalid_argument_before_sending() {
    let (base_url, state) = serve(vec![account_response()]);
    let base = client(&base_url);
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

#[cfg(feature = "tracing")]
mod tracing_tests {
    use super::*;
    use std::fmt;
    use tracing::field::{Field, Visit};
    use tracing::span::{Attributes, Id, Record};
    use tracing::{Event, Metadata, Subscriber};

    struct CaptureSubscriber(Arc<Mutex<Vec<String>>>);

    impl Subscriber for CaptureSubscriber {
        fn enabled(&self, metadata: &Metadata<'_>) -> bool {
            metadata.target() == "alsoasked"
        }

        fn new_span(&self, _: &Attributes<'_>) -> Id {
            Id::from_u64(1)
        }

        fn record(&self, _: &Id, _: &Record<'_>) {}

        fn record_follows_from(&self, _: &Id, _: &Id) {}

        fn event(&self, event: &Event<'_>) {
            let mut visitor = MessageVisitor::default();
            event.record(&mut visitor);
            if let Ok(mut entries) = self.0.lock() {
                entries.extend(visitor.messages);
            }
        }

        fn enter(&self, _: &Id) {}

        fn exit(&self, _: &Id) {}
    }

    #[derive(Default)]
    struct MessageVisitor {
        messages: Vec<String>,
    }

    impl Visit for MessageVisitor {
        fn record_debug(&mut self, field: &Field, value: &dyn fmt::Debug) {
            if field.name() == "message" {
                self.messages.push(format!("{value:?}"));
            }
        }

        fn record_str(&mut self, field: &Field, value: &str) {
            if field.name() == "message" {
                self.messages.push(value.to_owned());
            }
        }
    }

    struct PanicSubscriber;

    impl Subscriber for PanicSubscriber {
        fn enabled(&self, metadata: &Metadata<'_>) -> bool {
            metadata.target() == "alsoasked"
        }

        fn new_span(&self, _: &Attributes<'_>) -> Id {
            panic!("subscriber panic")
        }

        fn record(&self, _: &Id, _: &Record<'_>) {
            panic!("subscriber panic")
        }

        fn record_follows_from(&self, _: &Id, _: &Id) {
            panic!("subscriber panic")
        }

        fn event(&self, _: &Event<'_>) {
            panic!("subscriber panic")
        }

        fn enter(&self, _: &Id) {
            panic!("subscriber panic")
        }

        fn exit(&self, _: &Id) {
            panic!("subscriber panic")
        }
    }

    #[tokio::test(flavor = "current_thread")]
    async fn tracing_reports_attempts_responses_and_retries_without_the_api_key() {
        let (base_url, _state) = serve(vec![server_error_response(), account_response()]);
        let entries = Arc::new(Mutex::new(Vec::new()));
        let _guard = tracing::subscriber::set_default(CaptureSubscriber(Arc::clone(&entries)));
        let logged = Client::builder(API_KEY)
            .base_url(&base_url)
            .http_client(injected_builder())
            .max_retries(1)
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
    }

    #[tokio::test(flavor = "current_thread")]
    async fn a_panicking_tracing_subscriber_does_not_escape_the_sdk() {
        let (base_url, _state) = serve(vec![account_response()]);
        let _guard = tracing::subscriber::set_default(PanicSubscriber);
        let client = Client::builder(API_KEY)
            .base_url(&base_url)
            .http_client(injected_builder())
            .max_retries(0)
            .build()
            .unwrap_or_else(|error| panic!("client: {error}"));
        let account = client
            .get_account()
            .await
            .unwrap_or_else(|error| panic!("account: {error}"));
        assert_eq!(account.credits, 110);
    }
}
