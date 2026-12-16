//! Test your own code with an injected transport and a signed webhook.
//!
//! Run it with `cargo run --example testing`.

// snippet:start testing option.httpClient helper.verifyWebhook helper.signWebhookForTesting helper.sampleWebhookBody
use std::time::Duration;

use alsoasked::testing::{SAMPLE_WEBHOOK_BODY, sign_webhook_for_testing};
use alsoasked::{Client, ErrorKind, Transport, verify_webhook};
use jiff::Timestamp;

struct FakeTransport;

impl std::fmt::Debug for FakeTransport {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("FakeTransport").finish()
    }
}

impl Transport for FakeTransport {
    fn send(
        &self,
        _request: http::Request<bytes::Bytes>,
        _timeout: Duration,
    ) -> std::pin::Pin<
        Box<
            dyn Future<
                    Output = Result<
                        http::Response<bytes::Bytes>,
                        Box<dyn std::error::Error + Send + Sync>,
                    >,
                > + Send
                + '_,
        >,
    > {
        Box::pin(async move {
            let body = br#"{"id":"6G8QgoK9ar0E1pB7Rl0LN5mxljdAvBWb","name":"Example","email":"example@example.com","plan_type":"pro","credits":110,"web_credits":100,"api_credits":10,"credits_reset_at":"2023-02-01T00:00:00+00:00","registered_at":"2023-01-01T00:00:00+00:00"}"#;
            let mut response = http::Response::new(bytes::Bytes::from_static(body));
            response.headers_mut().insert(
                http::header::CONTENT_TYPE,
                http::HeaderValue::from_static("application/json"),
            );
            Ok(response)
        })
    }
}

#[tokio::main]
async fn main() -> Result<(), Box<dyn std::error::Error>> {
    let client = Client::builder("aa-sandbox-0000000000000000")
        .http_client(FakeTransport)
        .build()?;
    println!("Credits: {}", client.get_account().await?.credits);

    let signing_key = "0".repeat(96);
    let body = SAMPLE_WEBHOOK_BODY.as_bytes();
    let tampered = [body, b" "].concat();
    let now = Timestamp::now();
    let stale = Timestamp::now() - jiff::Span::new().seconds(301);

    for (label, sent, at) in [
        ("valid", body.to_vec(), now),
        ("tampered", tampered, now),
        ("stale", body.to_vec(), stale),
    ] {
        let headers = sign_webhook_for_testing(body, &signing_key, at);
        match verify_webhook(&sent, &headers, &signing_key) {
            Ok(event) => println!(
                "{label}: {} from {}",
                event.event_id.as_deref().unwrap_or("none"),
                event.environment.as_ref().map_or("unknown", |e| e.as_str())
            ),
            Err(error) if error.kind() == ErrorKind::WebhookVerification => {
                println!("{label}: WebhookVerificationError");
            }
            Err(error) => return Err(error.into()),
        }
    }
    // The other environment's event is authentic but not for this handler.
    let other = sign_webhook_for_testing(body, &signing_key, now);
    if let Ok(event) = verify_webhook(body, &other, &signing_key)
        && event.environment != Some(alsoasked::Environment::SANDBOX)
    {
        println!("other environment: ignored");
    }
    Ok(())
}
// snippet:end
