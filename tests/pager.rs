//! `SearchPager` keeps its place when a page request is cancelled.

use std::io::{Read, Write};
use std::net::TcpListener;
use std::thread;
use std::time::Duration;

use alsoasked::Client;

const API_KEY: &str = "aa-sandbox-key";
const PAGE_ONE: &str = r#"{"results":[{"id":"a","status":"success","terms":[]},{"id":"b","status":"success","terms":[]}],"total":3,"page":1}"#;
const PAGE_TWO: &str =
    r#"{"results":[{"id":"c","status":"success","terms":[]}],"total":3,"page":2}"#;

fn serve_pages() -> String {
    let listener = TcpListener::bind("127.0.0.1:0").unwrap_or_else(|error| panic!("bind: {error}"));
    let address = listener
        .local_addr()
        .unwrap_or_else(|error| panic!("address: {error}"));
    thread::spawn(move || {
        for stream in listener.incoming().take(4) {
            let Ok(mut stream) = stream else { break };
            let mut request = [0_u8; 4096];
            let read = stream.read(&mut request).unwrap_or(0);
            let request = String::from_utf8_lossy(&request[..read]);
            let (body, delay) = if request.contains("page=2") {
                (PAGE_TWO, Duration::from_millis(150))
            } else {
                (PAGE_ONE, Duration::ZERO)
            };
            if !delay.is_zero() {
                thread::sleep(delay);
            }
            let response = format!(
                "HTTP/1.1 200 OK\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{}",
                body.len(),
                body
            );
            drop(stream.write_all(response.as_bytes()));
            drop(stream.flush());
        }
    });
    format!("http://{address}/v1.1")
}

#[tokio::test]
async fn a_cancelled_page_request_resumes_at_the_same_page() {
    let base_url = serve_pages();
    let client = Client::builder(API_KEY)
        .base_url(&base_url)
        .max_retries(0)
        .build()
        .unwrap_or_else(|error| panic!("client: {error}"));
    let mut pager = client.iterate_searches(Some(1), Some(2));

    let first = pager
        .try_next()
        .await
        .unwrap_or_else(|error| panic!("first: {error}"));
    let second = pager
        .try_next()
        .await
        .unwrap_or_else(|error| panic!("second: {error}"));
    assert_eq!(first.map(|summary| summary.id), Some("a".to_owned()));
    assert_eq!(second.map(|summary| summary.id), Some("b".to_owned()));

    let staged = tokio::time::timeout(Duration::from_millis(30), pager.try_next()).await;
    assert!(
        staged.is_err(),
        "the page 2 request should still be pending"
    );

    let resumed = pager
        .try_next()
        .await
        .unwrap_or_else(|error| panic!("resume: {error}"));
    assert_eq!(resumed.map(|summary| summary.id), Some("c".to_owned()));
    assert!(
        pager
            .try_next()
            .await
            .unwrap_or_else(|error| panic!("end: {error}"))
            .is_none()
    );
}

#[cfg(feature = "futures-03")]
#[tokio::test]
async fn a_stream_page_request_in_flight_is_finished_by_try_next() {
    use core::future::poll_fn;
    use core::pin::Pin;

    use futures_core::Stream;

    let base_url = serve_pages();
    let client = Client::builder(API_KEY)
        .base_url(&base_url)
        .max_retries(0)
        .build()
        .unwrap_or_else(|error| panic!("client: {error}"));
    let mut pager = client.iterate_searches(Some(1), Some(2));

    let first = poll_fn(|cx| Pin::new(&mut pager).poll_next(cx)).await;
    let second = poll_fn(|cx| Pin::new(&mut pager).poll_next(cx)).await;
    assert!(matches!(
        first,
        Some(Ok(ref summary)) if summary.id == "a"
    ));
    assert!(matches!(
        second,
        Some(Ok(ref summary)) if summary.id == "b"
    ));

    let staged = tokio::time::timeout(
        Duration::from_millis(30),
        poll_fn(|cx| Pin::new(&mut pager).poll_next(cx)),
    )
    .await;
    assert!(
        staged.is_err(),
        "the page 2 request should still be pending"
    );

    let resumed = pager
        .try_next()
        .await
        .unwrap_or_else(|error| panic!("resume: {error}"));
    assert_eq!(resumed.map(|summary| summary.id), Some("c".to_owned()));
    assert!(
        pager
            .try_next()
            .await
            .unwrap_or_else(|error| panic!("end: {error}"))
            .is_none()
    );
}
