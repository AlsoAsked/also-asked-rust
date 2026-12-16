//! Wrap your own reqwest client as a `Transport`, with redirects off.
//!
//! Run it with `ALSOASKED_API_KEY` set to a sandbox key: `cargo run --example custom_transport`.

// snippet:start custom_http_client option.httpClient
use std::sync::atomic::{AtomicUsize, Ordering};
use std::time::Duration;

use alsoasked::{Client, Transport};
use bytes::Bytes;

#[derive(Debug)]
struct MyHttpClient {
    client: reqwest::Client,
    requests: std::sync::Arc<AtomicUsize>,
}

impl Transport for MyHttpClient {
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

#[tokio::main]
async fn main() -> Result<(), Box<dyn std::error::Error>> {
    let api_key = std::env::var("ALSOASKED_API_KEY")?;
    let requests = std::sync::Arc::new(AtomicUsize::new(0));
    let http = MyHttpClient {
        client: reqwest::Client::builder()
            .redirect(reqwest::redirect::Policy::none())
            .build()?,
        requests: std::sync::Arc::clone(&requests),
    };
    let mut builder = Client::builder(&api_key).http_client(http);
    if let Ok(base_url) = std::env::var("ALSOASKED_BASE_URL")
        && !base_url.is_empty()
    {
        builder = builder.base_url(&base_url);
    }
    let client = builder.build()?;
    let account = client.get_account().await?;
    println!(
        "Credits: {} after {} request",
        account.credits,
        requests.load(Ordering::Relaxed)
    );
    Ok(())
}
// snippet:end
