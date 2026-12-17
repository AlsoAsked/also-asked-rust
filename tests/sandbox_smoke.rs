//! The sandbox smoke suite: run by the push smoke job, the weekly health task and the release
//! verify job. It reads the account and rate limit first, and never prints response bodies.
//!
//! Without `ALSOASKED_API_KEY` (or `ALSOASKED_SANDBOX_KEY`) it skips, unless `ALSOASKED_SMOKE_RELEASE=1`,
//! which makes a missing key or a low threshold fail.

use std::time::Duration;

use alsoasked::{Client, Environment, ErrorKind};

const MIN_CREDITS: i64 = 40;
const MIN_RATE_REMAINING: i64 = 40;
const EXPECTED_ATTEMPTS: usize = 3;
const TERMS: [&str; 2] = ["alsoasked sandbox smoke", "when to plant broad beans"];

fn make_client(api_key: &str, max_retries: u32, max_retry_wait: Duration) -> Client {
    let built = Client::builder(api_key)
        .environment(Environment::SANDBOX)
        .max_retries(max_retries)
        .max_retry_wait(max_retry_wait)
        .build();
    match built {
        Ok(client) => client,
        Err(error) => panic!("client: {error}"),
    }
}

#[tokio::test]
#[ignore = "needs ALSOASKED_API_KEY"]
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
    let client = make_client(&api_key, 2, Duration::from_secs(60));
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

    let mut key = client.new_idempotency_key();
    let error = client
        .start_search(["[server_error]"])
        .idempotency_key(key.clone())
        .await
        .expect_err("server error");
    assert_eq!(error.kind(), ErrorKind::Server);
    assert_eq!(error.idempotency_key(), Some(&key));
    assert_eq!(
        error.attempts(),
        Some(u32::try_from(EXPECTED_ATTEMPTS).unwrap_or(u32::MAX)),
        "[server_error] request count"
    );

    key = client.new_idempotency_key();
    let error = client
        .start_search(["[unexpected_error]"])
        .idempotency_key(key.clone())
        .await
        .expect_err("unknown outcome");
    assert_eq!(error.kind(), ErrorKind::SearchOutcomeUnknown);
    assert_eq!(error.idempotency_key(), Some(&key));
    assert_eq!(
        error.attempts(),
        Some(u32::try_from(EXPECTED_ATTEMPTS).unwrap_or(u32::MAX)),
        "[unexpected_error] request count"
    );

    let rate_limit_started = std::time::Instant::now();
    let error = client
        .start_search(["[rate_limit]"])
        .await
        .expect_err("rate limit");
    assert_eq!(error.kind(), ErrorKind::RateLimit);
    assert_eq!(
        error.attempts(),
        Some(u32::try_from(EXPECTED_ATTEMPTS).unwrap_or(u32::MAX)),
        "[rate_limit] request count"
    );
    assert!(
        rate_limit_started.elapsed() >= Duration::from_secs(8),
        "[rate_limit] waited too briefly"
    );

    for (retries, wait) in [(0, Duration::from_secs(60)), (2, Duration::ZERO)] {
        let single = make_client(&api_key, retries, wait);
        let error = single
            .start_search(["[rate_limit]"])
            .await
            .expect_err("single rate limit");
        assert_eq!(error.kind(), ErrorKind::RateLimit);
        assert_eq!(error.attempts(), Some(1), "[rate_limit] one attempt");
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

    let many: Vec<String> = (0..251)
        .map(|index| format!("smoke term {index}"))
        .collect();
    let error = client
        .start_search(many)
        .depth(3)
        .await
        .expect_err("insufficient credits");
    assert_eq!(error.kind(), ErrorKind::InsufficientCredits);
    assert_eq!(error.attempts(), Some(1), "402 case request count");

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
