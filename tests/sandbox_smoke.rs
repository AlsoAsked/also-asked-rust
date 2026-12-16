//! The sandbox smoke suite (plan section 4.6): run by the push smoke job, the weekly health task and the
//! release verify job. It reads the account and rate limit first, and never prints response bodies.
//!
//! Without `ALSOASKED_API_KEY` (or `ALSOASKED_SANDBOX_KEY`) it skips, unless `ALSOASKED_SMOKE_RELEASE=1`,
//! which makes a missing key or a low threshold fail.

use std::sync::Arc;
use std::sync::atomic::{AtomicUsize, Ordering};
use std::time::Duration;

use alsoasked::{Client, Environment, ErrorKind, IdempotencyKey, Transport};
use bytes::Bytes;

const MIN_CREDITS: i64 = 40;
const MIN_RATE_REMAINING: i64 = 40;
const EXPECTED_ATTEMPTS: usize = 3;
const TERMS: [&str; 2] = ["alsoasked sandbox smoke", "when to plant broad beans"];

#[derive(Debug)]
struct CountingTransport {
    client: reqwest::Client,
    requests: Arc<AtomicUsize>,
}

impl Transport for CountingTransport {
    fn send(
        &self,
        request: http::Request<Bytes>,
        timeout: Duration,
    ) -> std::pin::Pin<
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
        Box::pin(async move {
            self.requests.fetch_add(1, Ordering::Relaxed);
            let (parts, body) = request.into_parts();
            let url = reqwest::Url::parse(&parts.uri.to_string())?;
            let mut built = reqwest::Request::new(parts.method, url);
            *built.headers_mut() = parts.headers;
            *built.body_mut() = Some(reqwest::Body::from(body));
            let response = tokio::time::timeout(timeout, self.client.execute(built))
                .await
                .map_err(|_| {
                    std::io::Error::new(std::io::ErrorKind::TimedOut, "headers timed out")
                })??;
            let status = response.status();
            let headers = response.headers().clone();
            let raw = response.bytes().await?;
            let mut out = http::Response::new(raw);
            *out.status_mut() = status;
            *out.headers_mut() = headers;
            Ok(out)
        })
    }
}

fn make_client(
    api_key: &str,
    requests: &Arc<AtomicUsize>,
    max_retries: u32,
    max_retry_wait: Duration,
) -> Client {
    let http = reqwest::Client::builder().build();
    let http = match http {
        Ok(client) => client,
        Err(error) => panic!("reqwest client: {error}"),
    };
    let built = Client::builder(api_key)
        .environment(Environment::SANDBOX)
        .max_retries(max_retries)
        .max_retry_wait(max_retry_wait)
        .http_client(CountingTransport {
            client: http,
            requests: Arc::clone(requests),
        })
        .build();
    match built {
        Ok(client) => client,
        Err(error) => panic!("client: {error}"),
    }
}

#[tokio::test]
#[expect(
    clippy::too_many_lines,
    reason = "the smoke suite is one ordered sequence of checks"
)]
async fn sandbox_smoke_suite() {
    let Ok(api_key) = std::env::var("ALSOASKED_API_KEY")
        .or_else(|_| std::env::var("ALSOASKED_SANDBOX_KEY"))
        .map_err(|_| ())
    else {
        assert!(
            std::env::var("ALSOASKED_SMOKE_RELEASE").as_deref() != Ok("1"),
            "ALSOASKED_API_KEY is required in a release verify job"
        );
        println!("no sandbox key; skipping the smoke suite");
        return;
    };
    let release = std::env::var("ALSOASKED_SMOKE_RELEASE").as_deref() == Ok("1");
    let requests = Arc::new(AtomicUsize::new(0));
    let client = make_client(&api_key, &requests, 2, Duration::from_secs(60));
    let account = client.get_account().await.expect("get_account");
    let remaining = account
        .meta
        .rate_limit
        .as_ref()
        .map_or(MIN_RATE_REMAINING, |limit| limit.remaining);
    println!(
        "sandbox account reachable; credits={} rate_remaining={remaining}",
        account.credits
    );
    if account.credits < MIN_CREDITS || remaining < MIN_RATE_REMAINING {
        let message = format!(
            "sandbox thresholds too low: credits={} (need {MIN_CREDITS}), rate remaining={remaining} (need {MIN_RATE_REMAINING})",
            account.credits
        );
        assert!(!release, "{message}");
        println!("skipping: {message}");
        return;
    }

    // The sandbox finishes [timeout] 120 s after the POST, so it starts first and is waited for last.
    let slow = client
        .start_search(["[timeout]"])
        .await
        .expect("timeout search");

    requests.store(0, Ordering::Relaxed);
    let mut key = client.new_idempotency_key();
    let error = client
        .start_search(["[server_error]"])
        .idempotency_key(key.clone())
        .await
        .expect_err("server error");
    assert_eq!(error.kind(), ErrorKind::Server);
    assert_eq!(error.idempotency_key(), Some(&key));
    assert_eq!(
        requests.load(Ordering::Relaxed),
        EXPECTED_ATTEMPTS,
        "[server_error] request count"
    );

    requests.store(0, Ordering::Relaxed);
    key = client.new_idempotency_key();
    let error = client
        .start_search(["[unexpected_error]"])
        .idempotency_key(key.clone())
        .await
        .expect_err("unknown outcome");
    assert_eq!(error.kind(), ErrorKind::SearchOutcomeUnknown);
    assert_eq!(error.idempotency_key(), Some(&key));
    assert_eq!(
        requests.load(Ordering::Relaxed),
        EXPECTED_ATTEMPTS,
        "[unexpected_error] request count"
    );

    requests.store(0, Ordering::Relaxed);
    let error = client
        .start_search(["[rate_limit]"])
        .await
        .expect_err("rate limit");
    assert_eq!(error.kind(), ErrorKind::RateLimit);
    assert_eq!(
        requests.load(Ordering::Relaxed),
        EXPECTED_ATTEMPTS,
        "[rate_limit] request count"
    );

    for (retries, wait) in [(0, Duration::from_secs(60)), (2, Duration::ZERO)] {
        let single_requests = Arc::new(AtomicUsize::new(0));
        let single = make_client(&api_key, &single_requests, retries, wait);
        let error = single
            .start_search(["[rate_limit]"])
            .await
            .expect_err("single rate limit");
        assert_eq!(error.kind(), ErrorKind::RateLimit);
        assert_eq!(
            single_requests.load(Ordering::Relaxed),
            1,
            "[rate_limit] one attempt"
        );
    }

    let replay_key = client.new_idempotency_key();
    let started = client
        .start_search(TERMS)
        .idempotency_key(replay_key.clone())
        .await
        .expect("started replay search");
    let replayed = client
        .perform_search(TERMS)
        .idempotency_key(replay_key)
        .await
        .expect("replayed search");
    assert_eq!(replayed.id, started.id, "replay returns the same search");
    assert!(
        replayed.meta.as_ref().is_some_and(|meta| meta.replayed),
        "replay is marked replayed"
    );

    requests.store(0, Ordering::Relaxed);
    let many: Vec<String> = (0..251)
        .map(|index| format!("smoke term {index}"))
        .collect();
    let error = client
        .start_search(many)
        .depth(3)
        .await
        .expect_err("insufficient credits");
    assert_eq!(error.kind(), ErrorKind::InsufficientCredits);
    assert_eq!(
        requests.load(Ordering::Relaxed),
        1,
        "402 case request count"
    );

    for term in ["[error]", "[no_results]", "[delay 1]"] {
        drop(
            client
                .start_search([term])
                .await
                .expect("start special term"),
        );
    }

    let mut pager = client.iterate_searches(Some(1), Some(100));
    let mut seen = 0;
    while seen < 2 {
        let Some(_summary) = pager.try_next().await.expect("iterate searches") else {
            break;
        };
        seen += 1;
    }

    let waited = client
        .wait_for_search(&slow.id)
        .wait_timeout(Duration::from_secs(150))
        .await
        .expect("slow search completes");
    assert!(waited.is_complete(), "[timeout] eventually completes");
    println!("sandbox smoke suite passed");
}

#[test]
fn idempotency_key_round_trips() {
    let key: IdempotencyKey = "smoke-key".parse().expect("key");
    assert_eq!(key.as_str(), "smoke-key");
}
